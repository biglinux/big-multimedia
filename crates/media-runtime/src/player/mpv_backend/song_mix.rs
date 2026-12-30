//! One song mixed into the next, by a single mpv.
//!
//! The song that plays is cut where the mix starts, and the next one, queued
//! after it, opens with a filter graph that reads the rest of the song before
//! it and fades one into the other. The sound server sees one stream, so pause,
//! speed, volume and the effects act on both songs.

use std::fs::File;
use std::os::fd::AsRawFd as _;
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::MpvBackend;
use super::backend::MpvClient;
use super::types::TargetSource;

/// What songs that may mix are brought to, so the output stays open from one to
/// the next.
const OUTPUT_RATE: u32 = 48_000;

/// The next song, queued in mpv, and the song that ends in it.
struct Waiting {
    path: String,
    previous: String,
    mix: Mix,
}

#[derive(Clone, Copy)]
struct Mix {
    /// Where the song before is cut, in its seconds.
    start: f64,
    /// The time its file gives its first sound, which mpv counts from zero.
    file_start: f64,
    seconds: f64,
    /// [`Own::gain`] of the song before.
    gain: f64,
}

/// What a file gets of its own while songs mix.
#[derive(Clone, Copy)]
struct Own {
    /// It keeps its channels and rate, and is not mixed.
    surround: bool,
    /// What it is multiplied by: its ReplayGain, and for a mono one what FFmpeg
    /// takes away when it makes two channels of one.
    gain: f64,
}

struct Tail {
    file: File,
    mix: Mix,
}

struct State {
    /// The `af` value of the effects alone, and the one mpv has.
    effects: String,
    applied: String,
    /// The `gapless-audio` mode the player asked for. A mix needs `yes`: the
    /// output closes between two formats with any other.
    gapless: &'static str,
    gapless_replaced: bool,
    replaygain: &'static str,
    /// Of the file that plays; [`None`] while songs do not mix. ReplayGain is
    /// then a filter of each file, since mpv's own acts at once on the end of
    /// the song before, still in the output's buffer.
    own: Option<Own>,
    waiting: Option<Waiting>,
    /// The file that plays has been heard. Until then mpv's position may be of
    /// the one before.
    started: bool,
    /// What the song that plays opened with; its graph is still in `af`.
    tail: Option<Tail>,
}

/// Locked after the mpv client where both are held.
pub(super) struct SongMix(Mutex<State>);

impl Default for SongMix {
    fn default() -> Self {
        Self(Mutex::new(State {
            effects: String::new(),
            applied: String::new(),
            gapless: "yes",
            gapless_replaced: false,
            replaygain: "no",
            own: None,
            waiting: None,
            started: false,
            tail: None,
        }))
    }
}

impl SongMix {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The song mpv goes on to by itself when the one that plays ends.
    pub(super) fn next_path(&self) -> Option<String> {
        self.state().waiting.as_ref().map(|next| next.path.clone())
    }

    /// Give the file mpv is opening its graph: the mix when it is the queued
    /// song, and its ReplayGain and the effects alone for any other.
    pub(super) fn file_opens(&self, mpv: &MpvClient) {
        let mut state = self.state();
        state.tail = None;
        state.started = false;
        // The queued song is the only one that is not first in the playlist.
        if let Some(next) = state.waiting.take()
            && mpv.get_property::<i64>("playlist-pos").unwrap_or(0) > 0
        {
            match File::open(big_media_engines::url::media_path(&next.previous)) {
                Ok(file) => {
                    state.tail = Some(Tail {
                        file,
                        mix: next.mix,
                    });
                }
                Err(error) => log::warn!("the end of a song is not mixed: {error}"),
            }
        }
        if state.own.is_some() {
            let track = opening_audio_track(mpv).unwrap_or_default();
            state.own = Some(Own::of(mpv, &track, state.replaygain));
        }
        state.apply(mpv, 0.0);
    }

    /// The output of the file is open, so the gapless mode no longer decides
    /// whether it closes.
    pub(super) fn playback_started(&self, mpv: &MpvClient) {
        let mut state = self.state();
        state.started = true;
        if state.waiting.is_none() && std::mem::take(&mut state.gapless_replaced) {
            mpv.set_property_logged("gapless-audio", state.gapless);
        }
    }

    /// A new output starts the graph over, which plays the rest of the song
    /// before again: once the mix is past, the file goes on without it.
    pub(super) fn output_changed(&self, mpv: &MpvClient) {
        let mut state = self.state();
        if state.started && state.tail.is_some() {
            let position = mpv.get_property::<f64>("time-pos").unwrap_or(0.0);
            if state.tail_is_over(position) {
                state.apply(mpv, position);
            }
        }
    }

    pub(super) fn set_gapless(&self, mpv: &MpvClient, mode: &'static str) {
        let mut state = self.state();
        state.gapless = mode;
        if !state.gapless_replaced {
            mpv.set_property_logged("gapless-audio", mode);
        }
    }

    /// Take `effects` as the effects' `af` value. The rest of a mix goes on
    /// from where it is.
    pub(super) fn set_effects(&self, mpv: &MpvClient, effects: String) {
        let mut state = self.state();
        state.effects = effects;
        let position = state.filtered_to(mpv);
        state.apply(mpv, position);
    }

    pub(super) fn set_replaygain(&self, mpv: &MpvClient, mode: &'static str) {
        self.state().replaygain = mode;
        self.replaygain_changed(mpv);
    }

    /// Level the file that plays anew.
    pub(super) fn replaygain_changed(&self, mpv: &MpvClient) {
        let mut state = self.state();
        let mixes = state.own.is_some();
        state.set_mixes(mpv, mixes);
    }
}

/// A shorter mix is not heard as one.
pub const LEAST_SECONDS: f64 = 0.5;

/// Seconds of a song, at `speed`, that mpv has filtered or handed to the output
/// before they are heard: measured up to 0.56 at 1x and 1.73 at 4x.
fn decoded_ahead(speed: f64) -> f64 {
    0.45_f64.mul_add(speed, 0.2)
}

impl State {
    /// Where the filters are in the file that plays.
    fn filtered_to(&self, mpv: &MpvClient) -> f64 {
        if !self.started {
            return 0.0;
        }
        let position = mpv.get_property::<f64>("time-pos").unwrap_or(0.0);
        position + decoded_ahead(mpv.get_property::<f64>("speed").unwrap_or(1.0))
    }

    fn tail_is_over(&self, position: f64) -> bool {
        let tail = self.tail.as_ref();
        tail.is_some_and(|tail| position > tail.mix.seconds)
    }

    /// Give the file that plays what it gets where songs mix or do not. mpv
    /// levels it itself unless a filter does.
    fn set_mixes(&mut self, mpv: &MpvClient, mixes: bool) {
        self.own = mixes.then(|| Own::of(mpv, PLAYING_TRACK, self.replaygain));
        let mode = if mixes { "no" } else { self.replaygain };
        mpv.set_property_logged("replaygain", mode);
        let position = self.filtered_to(mpv);
        self.apply(mpv, position);
    }

    /// Bring mpv's filters in step for a file at `position`.
    fn apply(&mut self, mpv: &MpvClient, position: f64) {
        if self.tail_is_over(position) {
            self.tail = None;
        }
        let filters = self.audio_filters(position);
        if filters != self.applied {
            mpv.set_property_logged("af", &*filters);
            self.applied = filters;
        }
    }

    /// The whole `af` value for a file at `position`.
    fn audio_filters(&self, position: f64) -> String {
        let graph = match (&self.tail, self.own) {
            (Some(tail), own) => {
                let gain = own.map_or(1.0, |own| own.gain);
                mix_graph(tail.file.as_raw_fd(), tail.mix, gain, position)
            }
            (None, Some(own)) => own.graph(),
            (None, None) => String::new(),
        };
        if graph.is_empty() {
            return self.effects.clone();
        }
        let own = format!("lavfi=graph=%{}%{graph}", graph.len());
        if self.effects.is_empty() {
            own
        } else {
            format!("{own},{}", self.effects)
        }
    }
}

/// FFmpeg's graph that fades the rest of the song open at `fd` out over the
/// input, `position` seconds into the mix; `gain` is the input's. The
/// descriptor's path holds no character a graph would read. Two loud songs add
/// up past full scale, which the limiter holds.
fn mix_graph(fd: i32, mix: Mix, gain: f64, position: f64) -> String {
    let Mix {
        start,
        file_start,
        seconds,
        gain: last_gain,
    } = mix;
    let from = start + position;
    // The demuxer lands on a packet before the point and `atrim` cuts to it.
    // `seek_point` counts from the first sound, `atrim` in the file's own time.
    let seek = (from - 1.0).max(0.0);
    let cut = from + file_start;
    let output = output_format();
    format!(
        "[in]{output},volume={gain},afade=t=in:d={seconds}:curve=qsin[next];\
         amovie=filename=/proc/self/fd/{fd}:seek_point={seek}:format_opts='protocol_whitelist=file',\
         atrim=start={cut},asetpts=PTS-STARTPTS+{position}/TB,{output},\
         afade=t=out:st=0:d={seconds}:curve=qsin,volume={last_gain}[last];\
         [next][last]amix=inputs=2:duration=first:normalize=0:dropout_transition=0,\
         alimiter=limit=1:level=0:latency=1[out]"
    )
}

fn output_format() -> String {
    format!("aformat=sample_rates={OUTPUT_RATE}:channel_layouts=stereo")
}

/// The audio track that plays, as mpv's properties name it.
const PLAYING_TRACK: &str = "current-tracks/audio";

impl Own {
    fn of(mpv: &MpvClient, track: &str, replaygain: &str) -> Self {
        let channels = mpv
            .get_property::<i64>(&format!("{track}/demux-channel-count"))
            .unwrap_or(2);
        let mono = if channels == 1 {
            std::f64::consts::SQRT_2
        } else {
            1.0
        };
        Self {
            surround: channels > 2,
            gain: mono * song_gain(mpv, track, replaygain),
        }
    }

    /// FFmpeg's graph for a file that no other mixes into; empty for none.
    fn graph(self) -> String {
        let volume = format!("volume={}", self.gain);
        match (self.surround, self.gain == 1.0) {
            (true, true) => String::new(),
            (true, false) => volume,
            (false, true) => output_format(),
            (false, false) => format!("{},{volume}", output_format()),
        }
    }
}

/// The factor mpv's ReplayGain in `mode` would apply to the song that `track`
/// names.
fn song_gain(mpv: &MpvClient, track: &str, mode: &str) -> f64 {
    if mode == "no" {
        return 1.0;
    }
    let read = |name: &str| {
        mpv.get_property::<f64>(&format!("{track}/replaygain-{mode}-{name}"))
            .ok()
    };
    let Some(decibels) = read("gain") else {
        return 1.0;
    };
    let preamp = mpv.get_property::<f64>("replaygain-preamp").unwrap_or(0.0);
    let gain = 10_f64.powf((decibels + preamp) / 20.0);
    // mpv lowers a gain that would clip the song's peak.
    read("peak")
        .filter(|peak| *peak > 0.0)
        .map_or(gain, |peak| gain.min(1.0 / peak))
}

/// The audio track of a file whose tracks mpv has listed and not chosen yet.
fn opening_audio_track(mpv: &MpvClient) -> Option<String> {
    let count = mpv.get_property::<i64>("track-list/count").unwrap_or(0);
    (0..count)
        .map(|index| format!("track-list/{index}"))
        .find(|track| {
            mpv.get_property::<String>(&format!("{track}/type"))
                .is_ok_and(|kind| kind == "audio")
        })
}

impl MpvBackend {
    /// Whether the player mixes songs. While it does, songs of one or two
    /// channels play in stereo at 48 kHz; the others keep their channels.
    pub fn set_song_mixes(&self, mixes: bool) {
        self.with_mpv(|mpv| {
            let mut state = self.song_mix.state();
            if state.own.is_some() != mixes {
                state.set_mixes(mpv, mixes);
            }
        });
    }

    /// Seconds of the song that plays that are past changing.
    pub fn decoded_ahead(&self) -> f64 {
        decoded_ahead(self.get_speed())
    }

    /// Mix `playing`, the song that plays, into `next` over `seconds`, from
    /// `start` seconds into it. mpv goes on to `next` by itself, reported as
    /// [`PlayerEvent::MixingInto`](super::PlayerEvent::MixingInto). A seek or
    /// another load gives the mix up. False when there is no file `next`: the
    /// song that plays keeps its whole end.
    pub fn mix_into(
        &self,
        playing: &str,
        next: &str,
        source: TargetSource,
        start: f64,
        seconds: f64,
    ) -> bool {
        if !super::playback::accepts(source, next)
            || !big_media_engines::url::media_path(next).is_file()
        {
            return false;
        }
        let mode = self.song_mix.state().replaygain;
        let (gain, file_start) = self.with_mpv(|mpv| {
            let file_start = mpv.get_property::<f64>("demuxer-start-time");
            (
                Own::of(mpv, PLAYING_TRACK, mode).gain,
                file_start.unwrap_or(0.0),
            )
        });
        let mut state = self.song_mix.state();
        let queued = self
            .queue_command("set", &["gapless-audio", "yes"])
            .and_then(|()| self.queue_command::<&str>("playlist-clear", &[]))
            .and_then(|()| self.queue_command("loadfile", &[next, "append", "-1", "pause=no"]))
            .and_then(|()| {
                self.queue_command("set", &["file-local-options/end", &start.to_string()])
            });
        if let Err(error) = queued {
            log::error!("a song is not mixed into the next: {error}");
            return false;
        }
        state.gapless_replaced = true;
        state.waiting = Some(Waiting {
            path: next.to_owned(),
            previous: playing.to_owned(),
            mix: Mix {
                start,
                file_start,
                seconds,
                gain,
            },
        });
        true
    }

    /// Whether the song that plays ends in `next`, over `seconds`.
    pub fn mixes_into(&self, next: &str, seconds: f64) -> bool {
        self.song_mix
            .state()
            .waiting
            .as_ref()
            .is_some_and(|waiting| waiting.path == next && waiting.mix.seconds == seconds)
    }

    /// Position and length of the song that plays, of one instant. [`None`]
    /// while another opens: what the last events said is of the one before.
    pub fn mix_clock(&self) -> Option<(f64, f64)> {
        if self.loading.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        self.with_mpv(|mpv| {
            let position = mpv.get_property::<f64>("time-pos").ok()?;
            Some((position, mpv.get_property::<f64>("duration").ok()?))
        })
    }

    /// Whether the song that plays ends in another.
    pub fn waits_to_mix(&self) -> bool {
        self.song_mix.state().waiting.is_some()
    }

    /// Whether the song before is still heard under the one that plays.
    pub fn is_mixing(&self) -> bool {
        let ends = self
            .song_mix
            .state()
            .tail
            .as_ref()
            .map(|tail| tail.mix.seconds);
        ends.is_some_and(|ends| self.get_position() < ends)
    }

    /// Let the song that plays go on to its own end.
    pub fn cancel_mix(&self) {
        let mut state = self.song_mix.state();
        if state.waiting.take().is_none() {
            return;
        }
        let _ = self.queue_command("set", &["file-local-options/end", "none"]);
        let _ = self.queue_command::<&str>("playlist-clear", &[]);
        let _ = self.queue_command("set", &["gapless-audio", state.gapless]);
        state.gapless_replaced = false;
    }

    /// mpv starts a graph over at every seek, which would play the rest of the
    /// song before again: call before one.
    pub(super) fn leave_mix(&self) {
        self.cancel_mix();
        let mut state = self.song_mix.state();
        if state.tail.take().is_some() {
            let filters = state.audio_filters(0.0);
            let _ = self.queue_command("set", &["af", &filters]);
            state.applied = filters;
        }
    }
}
