//! Which sound of a video its graph is of.

use std::path::{Path, PathBuf};

use big_media_runtime::player::mpv_backend::{TrackMetadata, TrackStream};

/// A sound track: a file and the track's place among its sounds.
#[derive(Clone, Debug, PartialEq)]
pub struct SoundSource {
    pub path: PathBuf,
    pub track: usize,
}

impl SoundSource {
    /// The sound of `file` that plays, or its first with the sound off, going
    /// by its `tracks`.
    pub fn playing(file: &Path, tracks: &[TrackMetadata]) -> Option<Self> {
        if !tracks.iter().any(|track| track.track_type == "audio") {
            return None;
        }
        let stream = TrackStream::selected(tracks, "audio").unwrap_or(TrackStream {
            file: None,
            index: 0,
        });
        let path = match &stream.file {
            Some(file) => big_media_engines::url::local_path(file)?,
            None => file.to_owned(),
        };
        Some(Self {
            path,
            track: stream.index,
        })
    }
}
