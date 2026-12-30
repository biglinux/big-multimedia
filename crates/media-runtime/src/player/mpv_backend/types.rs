//! What mpv tells the players: tracks, tags, events, and why a file ended.

/// Parameters for building the audio filter chain.
pub struct AudioEffects {
    pub normalize: bool,
    /// Voice noise reduction strength; 0 turns it off.
    pub nr_strength: f64,
    pub nr_model: big_audio_effects::noise_reduction::NoiseModel,
    /// Mix to mono before the denoiser.
    pub nr_mono: bool,
    /// Keep only speech, at this voice sensitivity (1 to 5).
    pub nr_voice_only: Option<u8>,
    /// Level in dB wanted at each equalizer band.
    pub eq_points: [f64; 10],
}

#[derive(Debug, Clone)]
pub struct TrackMetadata {
    pub id: i64,
    pub track_type: String,
    pub title: String,
    pub lang: String,
    pub selected: bool,
    pub codec: String,
    pub external: bool,
    /// The file an external track was loaded from; empty for the open media's.
    pub external_filename: String,
}

/// Where a track is read: the stream at `index` among the tracks of its type
/// in `file`, the external file mpv loaded it from, or in the open media when
/// `None`. For audio, the `0:a:{index}` FFmpeg reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackStream {
    pub file: Option<String>,
    pub index: usize,
}

impl TrackStream {
    /// The selected track of `track_type` (mpv's `audio` or `sub`) in
    /// `tracks`, mpv's track list, which keeps each file's streams in their
    /// order: its place among the tracks of that type in its file. `None`
    /// with no such track selected.
    #[must_use]
    pub fn selected(tracks: &[TrackMetadata], track_type: &str) -> Option<Self> {
        let position = tracks
            .iter()
            .position(|track| track.track_type == track_type && track.selected)?;
        Some(Self::at(tracks, position))
    }

    /// The track `id` of `track_type` in `tracks`, read as [`Self::selected`]
    /// reads it. mpv marks a second subtitle selected too, so the main one is
    /// found by its id (`sid`). `None` when no such track exists.
    #[must_use]
    pub fn with_id(tracks: &[TrackMetadata], track_type: &str, id: i64) -> Option<Self> {
        let position = tracks
            .iter()
            .position(|track| track.track_type == track_type && track.id == id)?;
        Some(Self::at(tracks, position))
    }

    fn at(tracks: &[TrackMetadata], position: usize) -> Self {
        let chosen = &tracks[position];
        let index = tracks[..position]
            .iter()
            .filter(|track| {
                track.track_type == chosen.track_type
                    && track.external_filename == chosen.external_filename
            })
            .count();
        Self {
            file: chosen.external.then(|| chosen.external_filename.clone()),
            index,
        }
    }
}

/// Live audio information from MPV (for music mode display).
#[derive(Debug, Clone, Default)]
pub struct AudioMetadata {
    pub sample_rate: i64,
    pub channels: String,
    pub format: String,
}

#[derive(Debug, Clone)]
pub enum PlayerEvent {
    PositionChanged(f64),
    DurationChanged(f64),
    PauseChanged(bool),
    /// Native discontinuity after SEEK followed by PLAYBACK_RESTART.
    Seeked(f64),
    RateChanged(f64),
    VolumeChanged(f64),
    MuteChanged(bool),
    FileLoaded,
    EndFile(EndReason),
    /// The song that played ended in this one, which mpv is opening by itself;
    /// stands in for the [`Self::EndFile`] of the first.
    MixingInto(String),
    /// The track list, after a file loads, a track is added, or another audio
    /// or subtitle track is chosen.
    TracksChanged(Vec<TrackMetadata>),
    ChaptersChanged(Vec<(f64, String)>),
    /// The media title changed. The song a radio station says is playing, apart
    /// from its address or name.
    MetadataChanged(Option<String>),
    /// Buffering state change: true when mpv is paused waiting for cache data
    /// (radio streams / slow network). Derived from `paused-for-cache` property.
    Buffering(bool),
    /// mpv has no file left to play (`idle-active` became true): the
    /// playlist ended, or playback was stopped.
    Idle,
    /// What [`super::MpvBackend::follow_changes`] follows changed.
    VideoChanged,
    /// Internal native receipt, consumed by the backend before UI delivery.
    AsyncCommandReply {
        id: u64,
        error: i32,
    },
    ScreenshotFinished(super::ScreenshotResult),
    ScreenshotTimedOut,
    Shutdown,
}

/// Why mpv stopped playing a file, from libmpv's `mpv_end_file_reason`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    /// The end of the file was reached.
    Eof,
    /// Stopped from outside, such as by loading another file.
    Stop,
    /// Stopped by the quit command or player shutdown.
    Quit,
    /// The file could not be played.
    Error,
    /// The audio output could not start; the file itself may be fine.
    AudioOutputFailed,
    /// The file was a playlist and its entries took its place.
    Redirect,
    /// A reason newer than this libmpv binding.
    Unknown(u32),
}

impl EndReason {
    /// What to tell the person when the audio output, not the file, failed.
    pub fn audio_output_failed_notice() -> String {
        big_media_data::i18n::i18n(
            "Sound could not start on the audio output. Check that your speakers or headphones are connected, or choose another Audio Output in Settings and reopen the player.",
        )
    }

    pub(super) fn from_mpv(reason: mpv_sys::mpv_end_file_reason) -> Self {
        match reason {
            mpv_sys::mpv_end_file_reason_MPV_END_FILE_REASON_EOF => Self::Eof,
            mpv_sys::mpv_end_file_reason_MPV_END_FILE_REASON_STOP => Self::Stop,
            mpv_sys::mpv_end_file_reason_MPV_END_FILE_REASON_QUIT => Self::Quit,
            mpv_sys::mpv_end_file_reason_MPV_END_FILE_REASON_ERROR => Self::Error,
            mpv_sys::mpv_end_file_reason_MPV_END_FILE_REASON_REDIRECT => Self::Redirect,
            other => Self::Unknown(other),
        }
    }

    /// From a whole `mpv_event_end_file`, whose error code outranks its reason.
    pub(super) fn from_end_file(
        reason: mpv_sys::mpv_end_file_reason,
        error: std::os::raw::c_int,
    ) -> Self {
        match error {
            mpv_sys::mpv_error_MPV_ERROR_AO_INIT_FAILED => Self::AudioOutputFailed,
            error if error < 0 => Self::Error,
            _ => Self::from_mpv(reason),
        }
    }
}

/// Who named a load target. mpv's guard against unsafe playlist entries does
/// not cover loads through its client API, so a list's targets must pass
/// [`big_media_engines::url::is_list_target`] at the load too.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum TargetSource {
    /// The person typed, picked or opened it.
    #[default]
    Person,
    /// A feed, an IPTV list or a playlist file named it.
    List(big_media_engines::url::ListOrigin),
}

/// Demuxer-cache sizing policy for the audio-only backend. Each profile is
/// a `(forward, back)` pair in `mpv` `demuxer-max-bytes` / `demuxer-max-back-bytes`
/// string form ("NMiB"). Switching profile at runtime is cheap: mpv
/// truncates the queue in-place to the new limit.
///
/// * `Music`: enough lookahead for gapless album playback.
/// * `Podcast`: one long stream with no gapless need, the smallest cache.
/// * `Radio`: the largest forward window, against network jitter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioCacheProfile {
    Music,
    Podcast,
    Radio,
}

impl AudioCacheProfile {
    #[must_use]
    pub(super) fn forward_bytes(self) -> &'static str {
        match self {
            Self::Music => "30MiB",
            Self::Podcast => "8MiB",
            Self::Radio => "64MiB",
        }
    }

    #[must_use]
    pub(super) fn back_bytes(self) -> &'static str {
        match self {
            Self::Music => "10MiB",
            Self::Podcast => "2MiB",
            Self::Radio => "4MiB",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{EndReason, TrackMetadata, TrackStream};

    fn track(kind: &str, selected: bool, external_filename: &str) -> TrackMetadata {
        TrackMetadata {
            id: 0,
            track_type: kind.to_owned(),
            title: String::new(),
            lang: String::new(),
            selected,
            codec: String::new(),
            external: !external_filename.is_empty(),
            external_filename: external_filename.to_owned(),
        }
    }

    /// The selected track's place among its file's audio streams is the
    /// `0:a:N` FFmpeg reads, whatever video and subtitle tracks come between.
    #[test]
    fn selected_audio_stream_counts_its_file_only() {
        let video = track("video", true, "");
        let tracks = [
            video.clone(),
            track("audio", false, ""),
            track("sub", false, ""),
            track("audio", true, ""),
            track("audio", false, "/music/dub.opus"),
        ];
        assert_eq!(
            TrackStream::selected(&tracks, "audio"),
            Some(TrackStream {
                file: None,
                index: 1
            })
        );
        let external = [
            video.clone(),
            track("audio", false, ""),
            track("audio", false, ""),
            track("audio", true, "/music/dub.opus"),
        ];
        assert_eq!(
            TrackStream::selected(&external, "audio"),
            Some(TrackStream {
                file: Some("/music/dub.opus".to_owned()),
                index: 0
            })
        );
        assert_eq!(
            TrackStream::selected(&[video, track("audio", false, "")], "audio"),
            None
        );
    }

    /// Values from `enum mpv_end_file_reason` in libmpv's client.h.
    #[test]
    fn end_reasons_follow_client_header() {
        for (raw, reason) in [
            (0, EndReason::Eof),
            (1, EndReason::Unknown(1)),
            (2, EndReason::Stop),
            (3, EndReason::Quit),
            (4, EndReason::Error),
            (5, EndReason::Redirect),
            (6, EndReason::Unknown(6)),
        ] {
            assert_eq!(EndReason::from_mpv(raw), reason, "reason {raw}");
        }
    }

    /// Error codes from `enum mpv_error` in libmpv's client.h: -14 is
    /// MPV_ERROR_AO_INIT_FAILED, -13 MPV_ERROR_LOADING_FAILED.
    #[test]
    fn end_file_error_names_output_failure() {
        assert_eq!(
            EndReason::from_end_file(4, -14),
            EndReason::AudioOutputFailed
        );
        assert_eq!(EndReason::from_end_file(4, -13), EndReason::Error);
        assert_eq!(EndReason::from_end_file(0, 0), EndReason::Eof);
    }
}
