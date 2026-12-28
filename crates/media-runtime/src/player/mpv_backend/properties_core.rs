//! Core playback properties: volume, speed, position, tracks, loop, cache,
//! screenshots, chapters and generic accessors.

use std::sync::PoisonError;

use super::MpvBackend;
use super::backend::KeepOpen;
#[cfg(feature = "video")]
use super::backend::REFERENCES;

impl MpvBackend {
    // The event thread applies mixer requests. Getters read the cached or
    // requested state and are safe to use from GTK handlers.
    pub fn set_volume(&self, volume: f64) {
        self.stream_volume.set_volume(volume);
        self.wake_event_loop();
    }

    pub fn get_volume(&self) -> f64 {
        self.stream_volume.snapshot().0
    }

    pub fn set_mute(&self, mute: bool) {
        self.stream_volume.set_mute(mute);
        self.wake_event_loop();
    }

    pub fn get_mute(&self) -> bool {
        self.stream_volume.snapshot().1
    }

    pub fn toggle_mute(&self) {
        self.set_mute(!self.get_mute());
    }

    pub fn get_position(&self) -> f64 {
        self.with_mpv(|m| m.get_property::<f64>("time-pos").unwrap_or(0.0))
    }

    pub fn get_duration(&self) -> f64 {
        self.with_mpv(|m| m.get_property::<f64>("duration").unwrap_or(0.0))
    }

    pub fn get_media_title(&self) -> Option<String> {
        self.with_mpv(super::backend::media_title)
    }

    /// The loaded file or address, a name that is not UTF-8 as its
    /// [`big_media_engines::url::path_text`] `file://` URI.
    pub fn get_current_file(&self) -> Option<String> {
        self.with_mpv(|m| super::backend::file_name(m, "path"))
    }

    pub fn is_paused(&self) -> bool {
        self.with_mpv(|m| m.get_property::<bool>("pause").unwrap_or(true))
    }

    pub fn set_speed(&self, speed: f64) {
        if (0.1..=5.0).contains(&speed) {
            let _ = self.queue_command("set", &["speed", &speed.to_string()]);
        }
    }

    pub fn is_seekable(&self) -> bool {
        self.with_mpv(|m| m.get_property::<bool>("seekable").unwrap_or(false))
    }

    /// Change the speed by `delta` within `min..=max`, reading and setting it
    /// in one go: a held key adds up, where reading back a queued set would
    /// repeat the same step.
    pub fn step_speed(&self, delta: f64, min: f64, max: f64) {
        self.with_mpv(|m| {
            let current = m.get_property::<f64>("speed").unwrap_or(1.0);
            m.set_property_logged("speed", (current + delta).clamp(min, max));
        });
    }

    pub fn get_speed(&self) -> f64 {
        self.with_mpv(|m| m.get_property::<f64>("speed").unwrap_or(1.0))
    }

    /// The playing audio track's id, -1 for none.
    pub fn audio_track(&self) -> i64 {
        self.with_mpv(|m| m.get_property::<i64>("aid").unwrap_or(-1))
    }

    /// The shown subtitle track's id, -1 for none. Read in both players:
    /// what a TV is sent names it.
    pub fn subtitle_track(&self) -> i64 {
        self.with_mpv(|m| m.get_property::<i64>("sid").unwrap_or(-1))
    }

    /// Play track `id`; a negative id plays no sound, since mpv refuses a
    /// negative track id.
    pub fn set_audio_track(&self, id: i64) {
        self.with_mpv(|m| {
            if id < 0 {
                m.set_property_logged("aid", false);
            } else {
                m.set_property_logged("aid", id);
            }
        });
    }

    /// Play the track FFmpeg numbers `stream` in the open file; `false` when it
    /// has no such sound.
    pub fn select_audio_stream(&self, stream: u32) -> bool {
        self.with_mpv(|m| {
            let count = m.get_property::<i64>("track-list/count").unwrap_or(0);
            let track = (0..count).find(|track| {
                let of = |name: &str| format!("track-list/{track}/{name}");
                m.get_property::<i64>(&of("ff-index")) == Ok(i64::from(stream))
                    && m.get_property::<String>(&of("type"))
                        .is_ok_and(|kind| kind == "audio")
            });
            let id = track.and_then(|track| {
                m.get_property::<i64>(&format!("track-list/{track}/id"))
                    .ok()
            });
            if let Some(id) = id {
                m.set_property_logged("aid", id);
            }
            id.is_some()
        })
    }

    /// The outputs sound can go to, as mpv's name and the words for a person.
    /// The first, `auto`, is the system's choice. Only those of the sound
    /// server, where there is one: ALSA names the same devices again.
    pub fn audio_outputs(&self) -> Vec<(String, String)> {
        #[derive(serde::Deserialize)]
        struct Output {
            name: String,
            description: String,
        }
        let list = self.with_mpv(|m| m.get_property::<String>("audio-device-list"));
        let list: Vec<Output> = match list.map(|list| serde_json::from_str(&list)) {
            Ok(Ok(list)) => list,
            Ok(Err(error)) => {
                log::warn!("mpv's audio outputs were not understood: {error}");
                Vec::new()
            }
            Err(error) => {
                log::warn!("mpv did not list the audio outputs: {error}");
                Vec::new()
            }
        };
        let server = ["pipewire/", "pulse/"]
            .into_iter()
            .find(|server| list.iter().any(|output| output.name.starts_with(server)));
        list.into_iter()
            .filter(|output| {
                output.name == "auto" || server.is_none_or(|server| output.name.starts_with(server))
            })
            .map(|output| (output.name, output.description))
            .collect()
    }

    /// Send the sound to the output mpv names `name`.
    pub fn set_audio_output(&self, name: &str) {
        self.with_mpv(|m| m.set_property_logged("audio-device", name.to_owned()));
    }

    /// Load an external sound file for the open video as a new track, and play
    /// it; `false` when mpv finds no sound in it.
    #[cfg(feature = "video")]
    #[must_use]
    pub fn add_audio_file(&self, path: &str) -> bool {
        self.add_track("audio-add", path)
    }

    /// Add the track in the local file at `path` with mpv's `command`, and
    /// select it. A list in disguise leads nowhere beside a stream either.
    #[cfg(feature = "video")]
    pub(super) fn add_track(&self, command: &str, path: &str) -> bool {
        let added = self.with_mpv(|m| {
            let follows = m.get_property("access-references").unwrap_or(false);
            if follows {
                m.set_property_logged(REFERENCES, false);
            }
            let added = m.command(command, &[path, "select"]).is_ok();
            if follows {
                m.set_property_logged(REFERENCES, true);
            }
            added
        });
        // The track menus list the new one only when told.
        if added {
            self.republish_tracks();
        }
        added
    }

    /// Largest sound delay, earlier or later, in seconds.
    pub const AUDIO_DELAY_LIMIT_SECONDS: f64 = 10.0;

    /// Seconds the sound plays after the picture; negative is earlier.
    pub fn audio_delay(&self) -> f64 {
        self.get_property_f64("audio-delay")
    }

    /// Held within ±[`Self::AUDIO_DELAY_LIMIT_SECONDS`].
    pub fn set_audio_delay(&self, delay: f64) {
        let delay = delay.clamp(
            -Self::AUDIO_DELAY_LIMIT_SECONDS,
            Self::AUDIO_DELAY_LIMIT_SECONDS,
        );
        self.with_mpv(|m| {
            m.set_property_logged("audio-delay", delay);
        });
    }

    pub fn set_audio_pitch_correction(&self, enable: bool) {
        self.with_mpv(|m| {
            m.set_property_logged("audio-pitch-correction", enable);
        });
    }

    /// Decibels over or under the volume the person chose, which stays as it is.
    pub fn set_volume_gain(&self, gain_db: f64) {
        self.with_mpv(|m| {
            m.set_property_logged("volume-gain", gain_db);
        });
    }

    pub fn volume_gain(&self) -> f64 {
        self.with_mpv(|m| m.get_property("volume-gain").unwrap_or(0.0))
    }

    pub fn set_volume_max(&self, max: i64) {
        self.with_mpv(|m| {
            m.set_property_logged("volume-max", max);
        });
        self.stream_volume.set_volume_max(max as f64);
        self.wake_event_loop();
    }

    /// Empty is Automatic, mpv's own `auto-safe`.
    pub fn set_audio_channels(&self, channels: &str) {
        let channels = if channels.is_empty() {
            "auto-safe"
        } else {
            channels
        };
        self.with_mpv(|m| {
            m.set_property_logged("audio-channels", channels.to_string());
        });
    }

    /// Send compressed surround formats to the receiver untouched, or decode
    /// them here again.
    pub fn toggle_audio_passthrough(&self) {
        const PASSTHROUGH_CODECS: &str = "ac3,eac3,dts,dts-hd,truehd";
        self.with_mpv(|m| {
            let on = m
                .get_property::<String>("audio-spdif")
                .unwrap_or_default()
                .is_empty();
            let codecs = if on { PASSTHROUGH_CODECS } else { "" };
            m.set_property_logged("audio-spdif", codecs.to_string());
        });
    }

    /// Whether playback stopped at the end of the file (`keep-open`).
    pub fn eof_reached(&self) -> bool {
        self.get_property_bool("eof-reached")
    }

    pub(crate) fn get_property_f64(&self, name: &str) -> f64 {
        self.with_mpv(|m| m.get_property(name).unwrap_or(0.0))
    }

    #[cfg(any(feature = "video", test))]
    pub(crate) fn get_property_string(&self, name: &str) -> String {
        self.with_mpv(|m| m.get_property::<String>(name).unwrap_or_default())
    }

    pub(crate) fn get_property_bool(&self, name: &str) -> bool {
        self.with_mpv(|m| {
            m.get_property::<String>(name)
                .is_ok_and(|v| v == "yes" || v == "true" || v == "1")
        })
    }

    /// Apply the `loop-mode` setting: `"file"`, `"playlist"`, anything else is off.
    pub fn set_loop_mode(&self, mode: &str) {
        let (file, playlist) = match mode {
            "file" => ("inf", "no"),
            "playlist" => ("no", "inf"),
            _ => ("no", "no"),
        };
        self.with_mpv(|m| {
            m.set_property_logged("loop-file", file.to_string());
            m.set_property_logged("loop-playlist", playlist.to_string());
        });
    }

    /// Both halves of the preference: saving on quit alone would keep
    /// resuming files saved while it was on.
    pub fn set_save_position(&self, enable: bool) {
        self.with_mpv(|m| {
            m.set_property_logged("save-position-on-quit", enable);
            m.set_property_logged("resume-playback", enable);
        });
    }

    pub fn set_screenshot_png_compression(&self, level: i64) {
        self.with_mpv(|m| {
            m.set_property_logged("screenshot-png-compression", level);
        });
    }

    pub fn set_screenshot_tag_colorspace(&self, enable: bool) {
        self.with_mpv(|m| {
            m.set_property_logged("screenshot-tag-colorspace", enable);
        });
    }

    pub fn set_screenshot_high_bit_depth(&self, enable: bool) {
        self.with_mpv(|m| {
            m.set_property_logged("screenshot-high-bit-depth", enable);
        });
    }

    /// What mpv does at the end of a file; waits while [`Self::hold_at_end`]
    /// holds every file there.
    pub fn set_keep_open(&self, mode: &str) {
        self.update_keep_open(|keep_open| keep_open.mode = mode.to_string());
    }

    /// [`Self::set_keep_open`] when `mode` is not the one asked for last, so a
    /// custom mpv option set over it since stays.
    pub fn follow_keep_open(&self, mode: &str) {
        let asked = self
            .keep_open
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .mode
            .clone();
        if asked != mode {
            self.set_keep_open(mode);
        }
    }

    /// Stop at the end of every file, whatever [`Self::set_keep_open`] asked
    /// for, until released with `false`.
    pub fn hold_at_end(&self, hold: bool) {
        if self.holds_at_end() != hold {
            self.update_keep_open(|keep_open| keep_open.held = hold);
        }
    }

    /// Show an image until another file takes its place.
    pub fn hold_images(&self) {
        self.with_mpv(|m| m.set_property_logged("image-display-duration", "inf"));
    }

    pub fn holds_at_end(&self) -> bool {
        self.keep_open
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .held
    }

    /// Whether mpv was asked to stop after each file of the list, and not only
    /// by [`Self::hold_at_end`].
    pub fn stops_after_each(&self) -> bool {
        let keep_open = self
            .keep_open
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        keep_open.mode == "always" && !keep_open.held
    }

    fn update_keep_open(&self, change: impl FnOnce(&mut KeepOpen)) {
        let value = {
            let mut keep_open = self
                .keep_open
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            change(&mut keep_open);
            if keep_open.held {
                "always".to_string()
            } else {
                keep_open.mode.clone()
            }
        };
        self.with_mpv(|m| m.set_property_logged("keep-open", value));
    }

    pub fn set_keep_open_pause(&self, enable: bool) {
        self.with_mpv(|m| {
            m.set_property_logged("keep-open-pause", if enable { "yes" } else { "no" });
        });
    }

    pub fn set_idle(&self, mode: &str) {
        self.with_mpv(|m| {
            m.set_property_logged("idle", mode.to_string());
        });
    }

    /// On loads every file ahead; off leaves it to mpv, which loads ahead only
    /// what comes from the network.
    pub fn set_cache(&self, enable: bool) {
        self.with_mpv(|m| {
            m.set_property_logged("cache", if enable { "yes" } else { "auto" });
        });
    }

    pub fn set_cache_secs(&self, secs: i64) {
        self.with_mpv(|m| {
            m.set_property_logged("cache-secs", secs);
        });
    }

    pub(super) fn set_audio_cache_profile(&self, profile: super::types::AudioCacheProfile) {
        let _ = self.queue_command("set", &["demuxer-max-bytes", profile.forward_bytes()]);
        let _ = self.queue_command("set", &["demuxer-max-back-bytes", profile.back_bytes()]);
    }

    pub fn set_cache_pause(&self, enable: bool) {
        self.with_mpv(|m| {
            m.set_property_logged("cache-pause", enable);
        });
    }

    pub fn set_cache_on_disk(&self, enable: bool) {
        self.with_mpv(|m| {
            m.set_property_logged("cache-on-disk", if enable { "yes" } else { "no" });
        });
    }

    pub fn set_demuxer_readahead_secs(&self, secs: f64) {
        self.with_mpv(|m| {
            m.set_property_logged("demuxer-readahead-secs", secs);
        });
    }

    pub fn get_chapter_count(&self) -> i64 {
        self.with_mpv(|m| m.get_property::<i64>("chapters").unwrap_or(0))
    }

    pub fn get_current_chapter(&self) -> i64 {
        self.with_mpv(|m| m.get_property::<i64>("chapter").unwrap_or(-1))
    }

    pub fn get_cache_buffering_state(&self) -> i64 {
        self.with_mpv(|m| m.get_property::<i64>("cache-buffering-state").unwrap_or(-1))
    }

    pub fn get_video_bitrate(&self) -> f64 {
        self.with_mpv(|m| m.get_property::<f64>("video-bitrate").unwrap_or(0.0))
    }

    pub fn get_audio_bitrate(&self) -> f64 {
        self.with_mpv(|m| m.get_property::<f64>("audio-bitrate").unwrap_or(0.0))
    }

    pub fn get_file_format(&self) -> String {
        self.with_mpv(|m| m.get_property::<String>("file-format").unwrap_or_default())
    }

    pub fn get_audio_codec_name(&self) -> String {
        self.with_mpv(|m| {
            m.get_property::<String>("audio-codec-name")
                .unwrap_or_default()
        })
    }

    pub fn get_video_codec(&self) -> String {
        self.with_mpv(|m| m.get_property::<String>("video-codec").unwrap_or_default())
    }

    pub fn set_preferred_audio_lang(&self, lang: &str) {
        self.with_mpv(|m| {
            m.set_property_logged("alang", lang.to_string());
        });
    }
}
