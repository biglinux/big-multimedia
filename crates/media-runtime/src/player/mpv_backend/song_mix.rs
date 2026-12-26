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
    seconds: f64,
    /// Loudness of the song before, as a factor of the next one's.
    gain: f64,
}

struct Tail {
    file: File,
    mix: Mix,
}

struct State {
    /// The `af` value of the effects alone.
    effects: String,
    /// The `gapless-audio` mode the player asked for. A mix needs `yes`: the
    /// output closes between two formats with any other.
    gapless: &'static str,
    gapless_replaced: bool,
    waiting: Option<Waiting>,
    /// What the song that plays opened with; its graph is still in `af`.
    tail: Option<Tail>,
}

/// Locked after the mpv client where both are held.
pub(super) struct SongMix(Mutex<State>);

impl Default for SongMix {
    fn default() -> Self {
        Self(Mutex::new(State {
            effects: String::new(),
            gapless: "yes",
            gapless_replaced: false,
            waiting: None,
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
    /// song, and the effects alone for any other.
    pub(super) fn file_opens(&self, mpv: &MpvClient) {
        let mut state = self.state();
        let had_tail = state.tail.take().is_some();
        let opening = mpv.get_property::<std::ffi::OsString>("path").ok();
        if let Some(next) = state.waiting.take()
            && opening.is_some_and(|path| path == next.path.as_str())
        {
            match File::open(big_media_engines::url::media_path(&next.previous)) {
                Ok(file) => {
                    let mut mix = next.mix;
                    mix.gain /= opening_song_gain(mpv);
                    state.tail = Some(Tail { file, mix });
                }
                Err(error) => log::warn!("the end of a song is not mixed: {error}"),
            }
        }
        if had_tail || state.tail.is_some() {
            mpv.set_property_logged("af", state.audio_filters(0.0));
        }
    }

    /// The output of the file is open, so the mode no longer decides whether
    /// it closes.
    pub(super) fn playback_started(&self, mpv: &MpvClient) {
        let mut state = self.state();
        if state.waiting.is_none() && std::mem::take(&mut state.gapless_replaced) {
            mpv.set_property_logged("gapless-audio", state.gapless);
        }
    }

    pub(super) fn set_gapless(&self, mpv: &MpvClient, mode: &'static str) {
        let mut state = self.state();
        state.gapless = mode;
        if !state.gapless_replaced {
            mpv.set_property_logged("gapless-audio", mode);
        }
    }

    /// Take `effects` as the effects' `af` value and return the whole one. The
    /// rest of a mix goes on from where it is.
    pub(super) fn with_effects(&self, mpv: &MpvClient, effects: String) -> String {
        let mut state = self.state();
        state.effects = effects;
        let position = mpv.get_property::<f64>("time-pos").unwrap_or(0.0);
        state
            .tail
            .take_if(|tail| position + LEAST_SECONDS > tail.mix.seconds);
        state.audio_filters(position)
    }
}

/// A shorter mix is not heard as one.
pub const LEAST_SECONDS: f64 = 0.5;

impl State {
    /// The whole `af` value for a song at `position`.
    fn audio_filters(&self, position: f64) -> String {
        let Some(tail) = &self.tail else {
            return self.effects.clone();
        };
        let graph = mix_graph(tail.file.as_raw_fd(), tail.mix, position);
        let mix = format!("lavfi=graph=%{}%{graph}", graph.len());
        if self.effects.is_empty() {
            mix
        } else {
            format!("{mix},{}", self.effects)
        }
    }
}

/// FFmpeg's graph that fades the rest of the song open at `fd` out over the
/// input, `position` seconds into the mix. The descriptor's path holds no
/// character a graph would read. Two loud songs add up past full scale, which
/// the limiter holds.
fn mix_graph(fd: i32, mix: Mix, position: f64) -> String {
    let Mix {
        start,
        seconds,
        gain,
    } = mix;
    let from = start + position;
    // The demuxer lands on a packet before the point and `atrim` cuts to it.
    let seek = (from - 1.0).max(0.0);
    format!(
        "[in]afade=t=in:d={seconds}:curve=qsin[next];\
         amovie=filename=/proc/self/fd/{fd}:seek_point={seek}:format_opts='protocol_whitelist=file',\
         atrim=start={from},asetpts=PTS-STARTPTS+{position}/TB,\
         afade=t=out:st=0:d={seconds}:curve=qsin,volume={gain}[last];\
         [next][last]amix=inputs=2:duration=first:normalize=0:dropout_transition=0,\
         alimiter=limit=1:level=0:latency=1[out]"
    )
}

/// The factor mpv's ReplayGain applies to the song that `track` names.
fn song_gain(mpv: &MpvClient, track: &str) -> f64 {
    let kind = match mpv.get_property::<String>("replaygain").as_deref() {
        Ok("track") => "track",
        Ok("album") => "album",
        _ => return 1.0,
    };
    let read = |name: &str| {
        mpv.get_property::<f64>(&format!("{track}/replaygain-{kind}-{name}"))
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

/// [`song_gain`] of a file whose tracks mpv has listed and not chosen yet.
fn opening_song_gain(mpv: &MpvClient) -> f64 {
    let count = mpv.get_property::<i64>("track-list/count").unwrap_or(0);
    (0..count)
        .map(|index| format!("track-list/{index}"))
        .find(|track| {
            mpv.get_property::<String>(&format!("{track}/type"))
                .is_ok_and(|kind| kind == "audio")
        })
        .map_or(1.0, |track| song_gain(mpv, &track))
}

impl MpvBackend {
    /// Mix `playing`, the song that plays, into `next` over `seconds`, from
    /// `start` seconds into it. mpv goes on to `next` by itself, reported as
    /// [`PlayerEvent::MixingInto`](super::PlayerEvent::MixingInto). A seek or
    /// another load gives the mix up. False when `next` cannot be opened: the
    /// song that plays keeps its whole end.
    pub fn mix_into(
        &self,
        playing: &str,
        next: &str,
        source: TargetSource,
        start: f64,
        seconds: f64,
    ) -> bool {
        if !super::playback::admits(source, next)
            || !big_media_engines::url::media_path(next).is_file()
        {
            return false;
        }
        let gain = self.with_mpv(|mpv| song_gain(mpv, "current-tracks/audio"));
        let mut state = self.song_mix.state();
        let queued = self
            .queue_command("set", &["gapless-audio", "yes"])
            .and_then(|()| self.queue_command::<&str>("playlist-clear", &[]))
            .and_then(|()| self.queue_command("loadfile", &[next, "append"]))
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
            let _ = self.queue_command("set", &["af", &state.effects]);
        }
    }
}
