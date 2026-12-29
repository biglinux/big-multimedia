//! [`MpvBackend`]: mpv from its start to its end, and the thread that reads its
//! events. `init_options` has the options it starts with.

mod client;
mod init_options;
mod opening;
mod volume;

use log::{debug, info};

use client::MpvEvent;

pub use client::MpvError;
pub(in crate::player::mpv_backend) use client::{MpvClient, queue_command};
#[cfg(feature = "video")]
pub(in crate::player::mpv_backend) use opening::REFERENCES;
use std::ffi::c_void;
#[cfg(feature = "video")]
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::queued_loads::QueuedLoads;
use super::song_mix::SongMix;
use super::{EndReason, PlayerEvent, TrackMetadata};
use crate::media::references::{References, references_of};
use init_options::{
    AUDIO_WATCH_LATER_OPTIONS, VIDEO_WATCH_LATER_OPTIONS, apply_audio_only_options,
    apply_audio_output, apply_custom_options, apply_playback_options, apply_preview_options,
    apply_video_options, apply_watch_later, parse_custom_options,
};

/// Last-seen property values of the event loop, plus events produced while
/// draining that must follow the properties polled in the same pass (so the
/// UI sees a coherent order on FileLoaded).
#[derive(Default)]
struct PollState {
    last_pos: f64,
    last_dur: f64,
    last_paused: Option<bool>,
    last_buffering: Option<bool>,
    last_eof: bool,
    last_title: String,
    opening: opening::Opening,
    /// mpv waits at this hook to be told what the file it opens may follow.
    about_to_open: Option<u64>,
    last_volume: Option<f64>,
    last_mute: Option<bool>,
    volume_changed: bool,
    audio_reconfigured: bool,
    last_rate: Option<f64>,
    seek_pending: bool,
    /// An observed playback property may have changed since the last read.
    state_changed: bool,
    /// A property of [`CHANGED_PROPERTIES`] changed since the last pass.
    video_changed: bool,
    /// A file is loaded and reports a playback position.
    has_position: bool,
    /// No file is loaded (`idle-active`).
    idle: bool,
    pending: Vec<PlayerEvent>,
}

impl PollState {
    fn reset_on_load(&mut self) {
        // A clip that ends before the next sample still left idle in between.
        self.idle = false;
        self.last_pos = -1.0;
        self.last_dur = -1.0;
        self.last_eof = false;
        self.last_title.clear();
        self.seek_pending = false;
        self.state_changed = true;
    }

    /// Only a playing file changes without mpv queuing an event: the position.
    fn playing(&self) -> bool {
        !self.idle && self.has_position && self.last_paused == Some(false) && !self.last_eof
    }
}

/// `observe_property` group of the properties the volume controls follow.
const VOLUME_PROPERTIES: u64 = 0;
/// `observe_property` group of the properties `poll_properties` reads.
const PLAYBACK_PROPERTIES: u64 = 1;
/// `observe_property` group of the chosen audio and subtitle tracks, which
/// the track list reports.
const TRACK_PROPERTIES: u64 = 2;
/// `observe_property` group of what `MpvBackend::follow_changes` reports.
const CHANGED_PROPERTIES: u64 = 3;
/// `observe_property` group of what `MpvBackend::drawing_changes` tells of.
#[cfg(feature = "video")]
const DRAWING_PROPERTIES: u64 = 4;

/// Reply id of a playlist entry of [`QueuedLoads`].
pub(in crate::player::mpv_backend) const QUEUED_LOAD: u64 = u64::MAX;

/// The `keep-open` mode the player asked for, and whether the cutting screen holds
/// every file at its end instead.
pub(in crate::player::mpv_backend) struct KeepOpen {
    pub(in crate::player::mpv_backend) mode: String,
    pub(in crate::player::mpv_backend) held: bool,
}

/// What the event loop tells the place that draws the picture.
#[cfg(feature = "video")]
#[derive(Default)]
pub(in crate::player::mpv_backend) struct Drawing {
    /// Given by [`MpvBackend::drawing_changes`].
    changed: OnceLock<async_channel::Sender<()>>,
    /// A picture of the open file has been on screen, so what mpv says of its
    /// output is of this file.
    pub(in crate::player::mpv_backend) is_shown: AtomicBool,
}

#[cfg(feature = "video")]
impl Drawing {
    fn tell(&self) {
        if let Some(changed) = self.changed.get() {
            // Full means that one is still to be read.
            let _ = changed.try_send(());
        }
    }
}

pub struct MpvBackend {
    #[cfg(feature = "video")]
    pub(in crate::player::mpv_backend) hwdec_before_filters: Mutex<Option<String>>,
    /// What `auto-safe` means once the render context names the GPU that draws.
    #[cfg(feature = "video")]
    pub(in crate::player::mpv_backend) drawing_gpu_decoders: OnceLock<&'static str>,
    #[cfg(feature = "video")]
    pub(in crate::player::mpv_backend) drawing: Arc<Drawing>,
    /// Locked mpv client. Drop uses mpv_terminate_destroy instead of plain
    /// mpv_destroy so libmpv internal threads are joined before teardown.
    pub(in crate::player::mpv_backend) mpv: Arc<Mutex<MpvClient>>,
    /// Raw mpv handle pointer, cached for lock-free async commands.
    /// mpv_command_async is internally thread-safe, so we don't need the mutex.
    /// The pointer is valid for the lifetime of the mpv instance (held by `mpv`).
    pub(in crate::player::mpv_backend) raw_mpv_handle: *mut mpv_sys::mpv_handle,
    pub(in crate::player::mpv_backend) running: Arc<AtomicBool>,
    /// Set to true by `load_file()`, cleared by the event loop on `FileLoaded`.
    /// Suppresses the eof-reached poll during file transitions to prevent
    /// spurious EndFile(0) events that cause unwanted queue advance.
    pub(in crate::player::mpv_backend) loading: Arc<AtomicBool>,
    pub(in crate::player::mpv_backend) audio_only: bool,
    /// Whether the file being opened resumes however short it is, unlike a song.
    pub(in crate::player::mpv_backend) short_file_resumes: Arc<AtomicBool>,
    pub(in crate::player::mpv_backend) keep_open: Mutex<KeepOpen>,
    pub(in crate::player::mpv_backend) screenshots: Arc<super::screenshots::Screenshots>,
    event_thread: Option<std::thread::JoinHandle<()>>,
    event_sender: async_channel::Sender<PlayerEvent>,
    /// Userdata of mpv's wakeup callback, and the way this side wakes the
    /// event loop. Dropped after Drop has run mpv_terminate_destroy, the last
    /// point mpv can call it.
    wakeup: Box<SyncSender<()>>,
    /// Tracks whether audio filters are currently set, so we can skip
    /// the expensive ao-reload when clearing an already-empty chain.
    pub(in crate::player::mpv_backend) has_af: AtomicBool,
    pub(in crate::player::mpv_backend) stream_volume: volume::VolumeControl,
    pub(in crate::player::mpv_backend) song_mix: Arc<SongMix>,
    pub(in crate::player::mpv_backend) queued_loads: Arc<QueuedLoads>,
    /// The person's subtitle distance from the bottom, in mpv's scaled pixels.
    #[cfg(feature = "video")]
    pub(in crate::player::mpv_backend) sub_margin_base: std::sync::atomic::AtomicI64,
    /// Scaled pixels added to `sub_margin_base` while controls cover the bottom.
    #[cfg(feature = "video")]
    pub(in crate::player::mpv_backend) sub_margin_lift: std::sync::atomic::AtomicI64,
    /// Scaled pixels the second subtitle keeps below the top while a header
    /// covers it.
    #[cfg(feature = "video")]
    pub(in crate::player::mpv_backend) secondary_sub_clearance: std::sync::atomic::AtomicI64,
}

// SAFETY: raw_mpv_handle points to an mpv_handle that lives as long as the
// Arc<Mutex<MpvClient>>; mpv_command_async, the call made on it off the lock, is
// thread-safe.
unsafe impl Send for MpvBackend {}
// SAFETY: as for Send: the one call a shared reference makes on
// raw_mpv_handle without the lock, mpv_command_async, is thread-safe.
unsafe impl Sync for MpvBackend {}

/// mpv calls this from its own threads whenever it queues an event.
unsafe extern "C" fn wake_event_loop(sender: *mut c_void) {
    // SAFETY: `sender` is the backend's boxed SyncSender, which outlives
    // mpv_terminate_destroy. try_send neither blocks nor calls into mpv.
    let sender = unsafe { &*sender.cast::<SyncSender<()>>() };
    let _ = sender.try_send(());
}

impl MpvBackend {
    /// Create a new MpvBackend using vo=libmpv for render API integration.
    /// `custom_options` are applied during initialization (e.g. "cache=yes,demuxer-max-bytes=512MiB")
    /// `audio_output` sets the audio driver (e.g. "pipewire", "pulse", "" for auto)
    ///
    /// # Errors
    ///
    /// mpv cannot be created or refuses an option.
    pub fn new(
        sender: async_channel::Sender<PlayerEvent>,
        custom_options: &str,
        audio_output: &str,
    ) -> Result<Self, MpvError> {
        let custom_opts = parse_custom_options(custom_options);

        let mpv = MpvClient::with_initializer(|init| {
            apply_video_options(init)?;
            apply_audio_output(init, audio_output);
            apply_playback_options(init)?;
            apply_watch_later(
                init,
                big_media_data::config::video::WATCH_LATER_RELATIVE,
                VIDEO_WATCH_LATER_OPTIONS,
            )?;
            apply_custom_options(init, &custom_opts);
            Ok(())
        })?;

        Ok(Self::finish_mpv_init(
            mpv,
            sender,
            "mpv-events",
            "MpvBackend initialized",
            false,
        ))
    }

    /// Create an audio engine using the saved output driver (empty means auto).
    ///
    /// # Errors
    ///
    /// mpv cannot be created or refuses an option.
    pub fn new_audio_only_with_output(
        sender: async_channel::Sender<PlayerEvent>,
        audio_output: &str,
    ) -> Result<Self, MpvError> {
        let mpv = MpvClient::with_initializer(|init| {
            apply_audio_only_options(init)?;
            apply_audio_output(init, audio_output);
            apply_watch_later(
                init,
                big_media_data::config::audio::WATCH_LATER_RELATIVE,
                AUDIO_WATCH_LATER_OPTIONS,
            )?;
            Ok(())
        })?;

        Ok(Self::finish_mpv_init(
            mpv,
            sender,
            "mpv-audio-events",
            "MpvBackend initialized (audio-only)",
            true,
        ))
    }

    /// Create an audio engine to hear files before they are converted. `heard`
    /// gets its events on the calling thread, which runs the main loop.
    ///
    /// # Errors
    ///
    /// mpv cannot be created or refuses an option.
    pub fn new_preview(heard: impl Fn(PlayerEvent) + 'static) -> Result<Self, MpvError> {
        let mpv = MpvClient::with_initializer(apply_preview_options)?;
        let (sender, events) = async_channel::bounded(64);
        gtk::glib::spawn_future_local(async move {
            while let Ok(event) = events.recv().await {
                heard(event);
            }
        });
        Ok(Self::start(
            mpv,
            sender,
            "mpv-preview",
            "MpvBackend initialized (preview)",
            true,
            |_| References::Refused,
        ))
    }

    fn finish_mpv_init(
        mpv: MpvClient,
        sender: async_channel::Sender<PlayerEvent>,
        thread_name: &str,
        init_log: &str,
        audio_only: bool,
    ) -> Self {
        Self::start(
            mpv,
            sender,
            thread_name,
            init_log,
            audio_only,
            references_of,
        )
    }

    /// `references` says what a target mpv is about to open may follow.
    fn start(
        mpv: MpvClient,
        sender: async_channel::Sender<PlayerEvent>,
        thread_name: &str,
        init_log: &str,
        audio_only: bool,
        references: fn(&str) -> References,
    ) -> Self {
        let volume_properties = [
            "current-ao",
            "audio-device",
            "ao-volume",
            "ao-mute",
            "volume",
            "mute",
        ]
        .map(|property| (property, VOLUME_PROPERTIES));
        let playback_properties = [
            "idle-active",
            "duration",
            "pause",
            "eof-reached",
            "speed",
            "media-title",
            "paused-for-cache",
        ]
        .map(|property| (property, PLAYBACK_PROPERTIES));
        // Only a picture's player follows the chosen tracks, for a TV.
        let track_properties = if audio_only {
            Vec::new()
        } else {
            vec![("aid", TRACK_PROPERTIES), ("sid", TRACK_PROPERTIES)]
        };
        for (property, group) in volume_properties
            .into_iter()
            .chain(playback_properties)
            .chain(track_properties)
        {
            if let Err(error) = mpv.observe_property(property, group) {
                log::error!("Cannot observe {property}: {error}");
            }
        }
        for (hook, stage) in [
            ("on_load", opening::ON_LOAD),
            ("on_preloaded", opening::ON_PRELOADED),
        ] {
            if let Err(error) = mpv.add_hook(hook, stage) {
                log::error!("Cannot follow files as they open, at {hook}: {error}");
            }
        }
        let raw_mpv_handle = mpv.raw_handle();
        let (wake_sender, wake) = std::sync::mpsc::sync_channel(1);
        let wakeup = Box::new(wake_sender);
        // SAFETY: the handle is live and `wakeup` outlives it (see the field).
        unsafe {
            mpv_sys::mpv_set_wakeup_callback(
                raw_mpv_handle,
                Some(wake_event_loop),
                std::ptr::from_ref::<SyncSender<()>>(&wakeup)
                    .cast_mut()
                    .cast(),
            );
        }
        let mpv = Arc::new(Mutex::new(mpv));
        let running = Arc::new(AtomicBool::new(true));
        let loading = Arc::new(AtomicBool::new(false));
        let short_file_resumes = Arc::new(AtomicBool::new(true));
        let stream_volume = volume::VolumeControl::new();
        let screenshots = Arc::new(super::screenshots::Screenshots::new());
        let song_mix = Arc::<SongMix>::default();
        let queued_loads = Arc::<QueuedLoads>::default();
        #[cfg(feature = "video")]
        let drawing = Arc::<Drawing>::default();
        let event_loop = EventLoop {
            mpv: mpv.clone(),
            running: running.clone(),
            loading: loading.clone(),
            short_file_resumes: short_file_resumes.clone(),
            sender: sender.clone(),
            volume: stream_volume.clone(),
            screenshots: screenshots.clone(),
            song_mix: song_mix.clone(),
            queued_loads: queued_loads.clone(),
            #[cfg(feature = "video")]
            drawing: drawing.clone(),
            references,
            wake,
        };
        let event_thread = std::thread::Builder::new()
            .name(thread_name.into())
            .spawn(move || event_loop.run())
            .expect("Failed to spawn mpv event thread");

        info!("{init_log}");
        Self {
            mpv,
            raw_mpv_handle,
            running,
            loading,
            audio_only,
            short_file_resumes,
            keep_open: Mutex::new(KeepOpen {
                mode: "yes".to_string(),
                held: false,
            }),
            screenshots,
            event_thread: Some(event_thread),
            event_sender: sender,
            wakeup,
            has_af: AtomicBool::new(false),
            #[cfg(feature = "video")]
            hwdec_before_filters: Mutex::new(None),
            #[cfg(feature = "video")]
            drawing_gpu_decoders: OnceLock::new(),
            #[cfg(feature = "video")]
            drawing,
            stream_volume,
            song_mix,
            queued_loads,
            #[cfg(feature = "video")]
            sub_margin_base: std::sync::atomic::AtomicI64::new(0),
            #[cfg(feature = "video")]
            sub_margin_lift: std::sync::atomic::AtomicI64::new(0),
            #[cfg(feature = "video")]
            secondary_sub_clearance: std::sync::atomic::AtomicI64::new(0),
        }
    }

    /// Make the event loop run a pass now, also when it waits with nothing loaded.
    ///
    /// Sent on the loop's own channel: mpv calls its wakeup callback for its
    /// own events, and `mpv_wakeup` promises no call per request, so a wake
    /// left to it could be lost and leave the loop, and Drop's join, waiting.
    pub(in crate::player::mpv_backend) fn wake_event_loop(&self) {
        // Full means a wake is already pending, which is all this asks for.
        let _ = self.wakeup.try_send(());
    }

    fn get_track_list_locked(mpv: &MpvClient) -> Result<Vec<TrackMetadata>, MpvError> {
        let count = mpv.get_property::<i64>("track-list/count")?;
        let mut tracks = Vec::new();
        for i in 0..count {
            let prefix = format!("track-list/{i}");
            let id = mpv
                .get_property::<i64>(&format!("{prefix}/id"))
                .unwrap_or(0);
            let track_type = mpv
                .get_property::<String>(&format!("{prefix}/type"))
                .unwrap_or_default();
            let title = mpv
                .get_property::<String>(&format!("{prefix}/title"))
                .unwrap_or_default();
            let lang = mpv
                .get_property::<String>(&format!("{prefix}/lang"))
                .unwrap_or_default();
            let selected = mpv
                .get_property::<String>(&format!("{prefix}/selected"))
                .is_ok_and(|value| value == "yes");
            let codec = mpv
                .get_property::<String>(&format!("{prefix}/codec"))
                .unwrap_or_default();
            let external = mpv
                .get_property::<String>(&format!("{prefix}/external"))
                .is_ok_and(|value| value == "yes");
            let external_filename = if external {
                file_name(mpv, &format!("{prefix}/external-filename")).unwrap_or_default()
            } else {
                String::new()
            };
            tracks.push(TrackMetadata {
                id,
                track_type,
                title,
                lang,
                selected,
                codec,
                external,
                external_filename,
            });
        }
        Ok(tracks)
    }

    pub fn get_track_list(&self) -> Vec<TrackMetadata> {
        self.with_mpv(|mpv| Self::get_track_list_locked(mpv).unwrap_or_default())
    }

    /// Report the track list again after a command changed it outside a file
    /// load, which is the only time the event loop reads it.
    #[cfg(feature = "video")]
    pub(in crate::player::mpv_backend) fn republish_tracks(&self) {
        let tracks = self.get_track_list();
        let _ = self
            .event_sender
            .try_send(PlayerEvent::TracksChanged(tracks));
    }

    fn get_chapters_locked(mpv: &MpvClient) -> Result<Vec<(f64, String)>, MpvError> {
        let count = mpv.get_property::<i64>("chapter-list/count")?;
        let prefix = big_media_data::i18n::i18n("Chapter");
        let mut chapters = Vec::new();
        for i in 0..count {
            let time = mpv
                .get_property::<f64>(&format!("chapter-list/{i}/time"))
                .unwrap_or(0.0);
            let raw_title = mpv
                .get_property::<String>(&format!("chapter-list/{i}/title"))
                .unwrap_or_default();
            chapters.push((time, chapter_title(raw_title, i, &prefix)));
        }
        Ok(chapters)
    }

    /// The current file's chapters as `(start seconds, title)`, read under one
    /// lock; empty when mpv has none or cannot list them.
    pub fn chapters(&self) -> Vec<(f64, String)> {
        self.with_mpv(|mpv| Self::get_chapters_locked(mpv).unwrap_or_default())
    }

    pub(in crate::player::mpv_backend) fn with_mpv<F, R>(&self, f: F) -> R
    where
        F: FnOnce(&MpvClient) -> R,
    {
        let guard = self
            .mpv
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        f(&guard)
    }
}

/// mpv's chapter title, or `<prefix> <n>` counting from one when the file
/// leaves it blank or "unnamed".
fn chapter_title(raw: String, index: i64, prefix: &str) -> String {
    if raw.is_empty()
        || raw.eq_ignore_ascii_case("(unnamed)")
        || raw.eq_ignore_ascii_case("unnamed")
    {
        format!("{prefix} {}", index + 1)
    } else {
        raw
    }
}

/// The background thread's share of the backend.
struct EventLoop {
    mpv: Arc<Mutex<MpvClient>>,
    running: Arc<AtomicBool>,
    loading: Arc<AtomicBool>,
    short_file_resumes: Arc<AtomicBool>,
    sender: async_channel::Sender<PlayerEvent>,
    volume: volume::VolumeControl,
    screenshots: Arc<super::screenshots::Screenshots>,
    song_mix: Arc<SongMix>,
    queued_loads: Arc<QueuedLoads>,
    #[cfg(feature = "video")]
    drawing: Arc<Drawing>,
    references: fn(&str) -> References,
    /// Signaled by mpv's wakeup callback and by `MpvBackend::wake_event_loop`.
    wake: Receiver<()>,
}

impl EventLoop {
    fn run(self) {
        let mut poll = PollState {
            volume_changed: true,
            state_changed: true,
            // mpv starts with nothing to play: only a later return to idle is news.
            idle: true,
            ..PollState::default()
        };
        let mut events = Vec::with_capacity(80);
        let handle = self
            .mpv
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .raw_handle();

        while self.running.load(Ordering::Relaxed) && !self.sender.is_closed() {
            for id in self.screenshots.withdraw_expired() {
                // SAFETY: Drop joins this thread before destroying the handle.
                // The registry still owns the staging file until terminal receipt.
                unsafe {
                    mpv_sys::mpv_abort_async_command(handle, id);
                }
                events.push(PlayerEvent::ScreenshotTimedOut);
            }
            let drained = {
                let mut guard = self
                    .mpv
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let drained = self.drain_event_queue(&mut guard, &mut poll, &mut events);
                poll_properties(&guard, &self.loading, &mut poll, &mut events);
                self.sync_volume(&guard, &mut poll, &mut events);
                drained
            };
            if !self.deliver(&mut events) {
                return;
            }
            if let Some(hook) = poll.about_to_open.take() {
                self.let_file_open(hook, &mut poll.opening);
            }
            let playing = poll.playing();
            if drained && !playing && !self.screenshots.has_requests() {
                // Paused, ended or with nothing loaded, nothing changes until
                // mpv queues an event or the UI asks for a volume change.
                if self.wake.recv().is_err() {
                    break;
                }
                continue;
            }
            // Every position change redraws the window: ten a second keep the
            // seek bar moving smoothly. Otherwise only screenshot deadlines
            // need a timer.
            let interval = if playing { 100 } else { 250 };
            // Wait on mpv's wakeup rather than sleeping: an event (a volume
            // change) is handled at once, and Drop's wakeup ends the wait
            // instead of the join sitting out the rest of the interval.
            if let Err(std::sync::mpsc::RecvTimeoutError::Disconnected) =
                self.wake.recv_timeout(Duration::from_millis(interval))
            {
                break;
            }
        }
        debug!("MPV event loop exited");
    }

    /// Say what the file mpv is about to open may follow, and let it go on.
    /// The file is read without the mpv mutex: a slow drive must not hold the
    /// window that waits for it.
    fn let_file_open(&self, hook: u64, opening: &mut opening::Opening) {
        let mpv = || {
            self.mpv
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
        let target = file_name(&mpv(), "path");
        let references = target.map_or(References::Refused, |target| (self.references)(&target));
        let mpv = mpv();
        opening.starts(&mpv, references);
        go_on(&mpv, hook);
    }

    fn sync_volume(&self, mpv: &MpvClient, poll: &mut PollState, events: &mut Vec<PlayerEvent>) {
        let Some((volume, mute)) = self.volume.sync(
            mpv,
            std::mem::take(&mut poll.volume_changed),
            std::mem::take(&mut poll.audio_reconfigured),
            poll.playing(),
        ) else {
            return;
        };
        if poll
            .last_volume
            .is_none_or(|last| (last - volume).abs() > 0.01)
        {
            poll.last_volume = Some(volume);
            events.push(PlayerEvent::VolumeChanged(volume));
        }
        if poll.last_mute != Some(mute) {
            poll.last_mute = Some(mute);
            events.push(PlayerEvent::MuteChanged(mute));
        }
    }

    /// Send the events to the window. Called without the mpv lock, which the
    /// window may need before it can make room in the channel. Returns `false`
    /// once the loop must stop.
    fn deliver(&self, events: &mut Vec<PlayerEvent>) -> bool {
        for event in events.drain(..) {
            let mut event = match event {
                PlayerEvent::AsyncCommandReply { id, error } => {
                    let Some(result) = self.screenshots.complete(id, error) else {
                        continue;
                    };
                    PlayerEvent::ScreenshotFinished(result)
                }
                other => other,
            };
            loop {
                match self.sender.try_send(event) {
                    Ok(()) => break,
                    Err(async_channel::TrySendError::Full(back))
                        if self.running.load(Ordering::Relaxed) =>
                    {
                        event = back;
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => return false,
                }
            }
        }
        true
    }

    /// Take up to 64 events under the mpv lock, without sending or waiting, so
    /// that many at once do not hold the lock. Returns whether mpv's queue was
    /// emptied: only then does mpv call the wakeup callback for the next event.
    fn drain_event_queue(
        &self,
        mpv: &mut MpvClient,
        poll: &mut PollState,
        events: &mut Vec<PlayerEvent>,
    ) -> bool {
        for _ in 0..64 {
            let Some(event) = self.next_event(mpv, poll) else {
                return true;
            };
            let shutdown = matches!(&event, PlayerEvent::Shutdown);
            events.push(event);
            if shutdown {
                break;
            }
        }
        false
    }

    /// Pull the next event worth reporting; `None` once mpv's queue is empty.
    /// Lifecycle events update `loading` and `poll` on the way.
    fn next_event(&self, mpv: &mut MpvClient, poll: &mut PollState) -> Option<PlayerEvent> {
        loop {
            let event = match mpv.wait_event(0.0)? {
                Ok(event) => event,
                Err(MpvError::Raw(_)) => continue,
                Err(_) => return None,
            };
            match event {
                MpvEvent::AudioReconfig => {
                    poll.volume_changed = true;
                    poll.audio_reconfigured = true;
                    self.song_mix.output_changed(mpv);
                }
                #[cfg(feature = "video")]
                MpvEvent::VideoReconfig => self.drawing.tell(),
                MpvEvent::PropertyChange(VOLUME_PROPERTIES) => poll.volume_changed = true,
                // Between two files the list is empty, and FileLoaded reports the
                // next one. A list read later in the same pass replaces the one
                // FileLoaded left pending, so the newest arrives last.
                MpvEvent::PropertyChange(TRACK_PROPERTIES) => {
                    if let Ok(tracks) = MpvBackend::get_track_list_locked(mpv)
                        && !tracks.is_empty()
                    {
                        poll.pending
                            .retain(|event| !matches!(event, PlayerEvent::TracksChanged(_)));
                        poll.pending.push(PlayerEvent::TracksChanged(tracks));
                    }
                }
                MpvEvent::PropertyChange(CHANGED_PROPERTIES) => poll.video_changed = true,
                #[cfg(feature = "video")]
                MpvEvent::PropertyChange(DRAWING_PROPERTIES) => self.drawing.tell(),
                MpvEvent::PropertyChange(_) => poll.state_changed = true,
                MpvEvent::Seek => poll.seek_pending = true,
                MpvEvent::PlaybackRestart => {
                    #[cfg(feature = "video")]
                    {
                        self.drawing.is_shown.store(true, Ordering::Relaxed);
                        self.drawing.tell();
                    }
                    self.song_mix.playback_started(mpv);
                    if std::mem::take(&mut poll.seek_pending)
                        && let Ok(position) = mpv.get_property::<f64>("time-pos")
                        && position.is_finite()
                        && position >= 0.0
                    {
                        return Some(PlayerEvent::Seeked(position));
                    }
                }
                MpvEvent::FileLoaded => {
                    self.loading.store(false, Ordering::Relaxed);
                    poll.reset_on_load();
                    if let Ok(tracks) = MpvBackend::get_track_list_locked(mpv) {
                        poll.pending.push(PlayerEvent::TracksChanged(tracks));
                    }
                    if let Ok(chapters) = MpvBackend::get_chapters_locked(mpv) {
                        poll.pending.push(PlayerEvent::ChaptersChanged(chapters));
                    }
                    return Some(PlayerEvent::FileLoaded);
                }
                MpvEvent::EndFile(reason) => {
                    #[cfg(feature = "video")]
                    self.drawing.is_shown.store(false, Ordering::Relaxed);
                    poll.seek_pending = false;
                    poll.last_eof = true;
                    let next = self
                        .song_mix
                        .next_path()
                        .filter(|_| reason == EndReason::Eof);
                    return Some(
                        next.map_or(PlayerEvent::EndFile(reason), PlayerEvent::MixingInto),
                    );
                }
                MpvEvent::Shutdown => return Some(PlayerEvent::Shutdown),
                MpvEvent::Hook {
                    id,
                    stage: opening::ON_LOAD,
                } => poll.about_to_open = Some(id),
                MpvEvent::Hook { id, .. } => {
                    self.song_mix.file_opens(mpv);
                    start_over_unless_resumable(
                        mpv,
                        self.short_file_resumes.load(Ordering::Relaxed),
                    );
                    if poll.opening.opened(mpv, id) {
                        go_on(mpv, id);
                    }
                }
                MpvEvent::CommandReply {
                    id: opening::NEIGHBORS,
                    ..
                } => {
                    if let Some(hook) = poll.opening.neighbors_read() {
                        go_on(mpv, hook);
                    }
                }
                MpvEvent::CommandReply {
                    id: QUEUED_LOAD,
                    error,
                } => {
                    if error < 0 {
                        log::error!("mpv refused a playlist entry: {}", MpvError::Raw(error));
                    }
                    self.queued_loads.answered(|arguments| {
                        mpv.command_async(QUEUED_LOAD, "loadfile", arguments)
                    });
                }
                MpvEvent::CommandReply { id: 0, error } => {
                    if error < 0 {
                        log::error!(
                            "Asynchronous playback command failed: {}",
                            MpvError::Raw(error)
                        );
                    }
                }
                MpvEvent::CommandReply { id, error } => {
                    return Some(PlayerEvent::AsyncCommandReply { id, error });
                }
                MpvEvent::Other => {}
            }
        }
    }
}

/// Let mpv go on past `hook` with the file it opens.
fn go_on(mpv: &MpvClient, hook: u64) {
    if let Err(error) = mpv.continue_hook(hook) {
        log::error!("Cannot let a file go on opening: {error}");
    }
}

/// Read the position, and the observed playback properties when mpv reported
/// a change, pushing diff-based `PlayerEvent`s once per pass of the event loop.
fn poll_properties(
    mpv: &MpvClient,
    loading: &AtomicBool,
    poll: &mut PollState,
    events: &mut Vec<PlayerEvent>,
) {
    events.append(&mut poll.pending);
    if std::mem::take(&mut poll.video_changed) {
        events.push(PlayerEvent::VideoChanged);
    }
    let position = mpv.get_property::<f64>("time-pos");
    poll.has_position = position.is_ok();
    if let Ok(pos) = position
        && (pos - poll.last_pos).abs() > 0.05
    {
        poll.last_pos = pos;
        events.push(PlayerEvent::PositionChanged(pos));
    }
    if !std::mem::take(&mut poll.state_changed) {
        return;
    }
    let idle = mpv.get_property::<bool>("idle-active").unwrap_or(false);
    if idle && !poll.idle {
        events.push(PlayerEvent::Idle);
    }
    poll.idle = idle;
    if let Ok(dur) = mpv.get_property::<f64>("duration")
        && (dur - poll.last_dur).abs() > 0.1
    {
        poll.last_dur = dur;
        events.push(PlayerEvent::DurationChanged(dur));
    }
    if let Ok(paused) = mpv.get_property::<bool>("pause")
        && poll.last_paused != Some(paused)
    {
        poll.last_paused = Some(paused);
        events.push(PlayerEvent::PauseChanged(paused));
    }
    // While a file loads, eof-reached still describes the previous one.
    if !loading.load(Ordering::Relaxed)
        && let Ok(eof) = mpv.get_property::<bool>("eof-reached")
    {
        if eof && !poll.last_eof {
            events.push(PlayerEvent::EndFile(EndReason::Eof));
        }
        poll.last_eof = eof;
    }
    if let Ok(rate) = mpv.get_property::<f64>("speed")
        && rate.is_finite()
        && rate > 0.0
        && poll.last_rate != Some(rate)
    {
        poll.last_rate = Some(rate);
        events.push(PlayerEvent::RateChanged(rate));
    }
    if let Some(title) = media_title(mpv)
        && !title.is_empty()
        && title != poll.last_title
    {
        poll.last_title = title;
        let song = ["icy-title", "title"].iter().find_map(|key| {
            text_property(mpv, &format!("metadata/by-key/{key}"))
                .filter(|song| !song.trim().is_empty())
        });
        events.push(PlayerEvent::MetadataChanged(song));
    }
    if let Ok(buffering) = mpv.get_property::<bool>("paused-for-cache")
        && poll.last_buffering != Some(buffering)
    {
        poll.last_buffering = Some(buffering);
        events.push(PlayerEvent::Buffering(buffering));
    }
}

impl MpvBackend {
    /// Report, as [`PlayerEvent::VideoChanged`], the first picture decoded and
    /// every change to its light, colors and filters.
    #[cfg(feature = "video")]
    pub fn follow_changes(&self) {
        self.with_mpv(|mpv| {
            for property in [
                "contrast",
                "brightness",
                "gamma",
                "saturation",
                "hue",
                "vf",
                "sharpen",
                "deband",
                "video-dec-params",
            ] {
                if let Err(error) = mpv.observe_property(property, CHANGED_PROPERTIES) {
                    log::error!("Cannot observe {property}: {error}");
                }
            }
        });
    }

    /// Hears, once now, at each file's first picture and at each change, that
    /// [`Self::needs_gl`] may answer otherwise. For the one place that draws
    /// the picture: a second call hears nothing.
    #[cfg(feature = "video")]
    pub fn drawing_changes(&self) -> async_channel::Receiver<()> {
        let (changed, changes) = async_channel::bounded(1);
        if self.drawing.changed.set(changed).is_ok() {
            self.with_mpv(|mpv| {
                for property in super::properties_rendering::GL_ONLY {
                    if let Err(error) = mpv.observe_property(property, DRAWING_PROPERTIES) {
                        log::error!("Cannot observe {property}: {error}");
                    }
                }
            });
        }
        changes
    }

    /// When resume is on, save the loaded file's position now and stop mpv
    /// from saving again on quit. mpv's own save runs only at teardown, after
    /// a stop has already unloaded the file, and would keep a finished file's
    /// end position; such a file is forgotten instead, as resuming there
    /// would reopen on its last frame and end at once.
    pub fn save_resume_position(&self) {
        self.with_mpv(|mpv| {
            if !mpv
                .get_property::<bool>("save-position-on-quit")
                .unwrap_or(false)
            {
                return;
            }
            let short_resumes = self.short_file_resumes.load(Ordering::Relaxed);
            let command = if forgets_position(mpv, short_resumes) {
                "delete-watch-later-config"
            } else {
                "write-watch-later-config"
            };
            let _ = mpv.command(command, &[]);
            mpv.set_property_logged("save-position-on-quit", false);
        });
    }
}

/// A shorter file is a song, heard from its start.
pub const SONG_SECONDS: f64 = 20.0 * 60.0;

/// Whether the loaded file is a song. A length mpv does not know counts as one.
fn is_song(mpv: &MpvClient, short_file_resumes: bool) -> bool {
    !short_file_resumes && mpv.get_property::<f64>("duration").unwrap_or(0.0) < SONG_SECONDS
}

/// Start the opening file from its beginning when it is a song, or when its
/// saved position is at its end, where it would end at once. Runs at
/// `on_preloaded`, after mpv set the resume `start` and before it seeks there.
/// With resume off, `start` is the person's own and stays.
fn start_over_unless_resumable(mpv: &MpvClient, short_file_resumes: bool) {
    if !mpv.get_property::<bool>("resume-playback").unwrap_or(false) {
        return;
    }
    let start = mpv
        .get_property::<String>("file-local-options/start")
        .ok()
        .and_then(|start| start.parse::<f64>().ok());
    let Some(start) = start else {
        return;
    };
    let at_end = mpv
        .get_property::<f64>("duration")
        .is_ok_and(|duration| duration > 0.0 && start >= duration - 1.0);
    if at_end || is_song(mpv, short_file_resumes) {
        mpv.set_property_logged("file-local-options/start", "none");
    }
}

/// The file name mpv holds in `property` (`path`, `playlist/N/filename`): a
/// name that is not UTF-8 as its [`big_media_engines::url::path_text`]
/// `file://` URI.
pub(in crate::player::mpv_backend) fn file_name(mpv: &MpvClient, property: &str) -> Option<String> {
    let name = mpv.get_property::<std::ffi::OsString>(property).ok()?;
    Some(big_media_engines::url::path_text(std::path::Path::new(&name)).into_owned())
}

/// mpv's `media-title`: the file name when the file has no title, which need
/// not be UTF-8.
pub(in crate::player::mpv_backend) fn media_title(mpv: &MpvClient) -> Option<String> {
    text_property(mpv, "media-title")
}

/// A property whose bytes come from the media and need not be UTF-8.
fn text_property(mpv: &MpvClient, property: &str) -> Option<String> {
    let text = mpv.get_property::<std::ffi::OsString>(property).ok()?;
    Some(text.to_string_lossy().into_owned())
}

/// Resume is on and the loaded file has no position worth keeping: it is a
/// song, or at its end, where it would reopen and end at once.
pub(in crate::player::mpv_backend) fn forgets_position(
    mpv: &MpvClient,
    short_file_resumes: bool,
) -> bool {
    mpv.get_property::<bool>("save-position-on-quit")
        .unwrap_or(false)
        && (mpv.get_property::<bool>("eof-reached").unwrap_or(false)
            || is_song(mpv, short_file_resumes))
}

impl Drop for MpvBackend {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        // A full channel may have the worker waiting for a GUI that is itself
        // inside Drop: closing fails its next send, and the wakeup ends a wait
        // with nothing loaded.
        self.event_sender.close();
        self.wake_event_loop();
        if let Some(handle) = self.event_thread.take() {
            let _ = handle.join();
        }

        self.save_resume_position();
        self.mpv
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .terminate_destroy();
        self.screenshots.clear_after_termination();

        info!("MpvBackend dropped (mpv_terminate_destroy)");
    }
}

#[cfg(test)]
#[cfg(not(miri))]
mod tests;
