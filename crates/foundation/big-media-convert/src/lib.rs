// SPDX-License-Identifier: MIT
//! Conversion engine of the BigLinux media converters: what a conversion is
//! ([`Job`]) and running it ([`run`]) with FFmpeg as a separate process.
//!
//! It knows nothing of GTK. [`run`] blocks, so call it from a worker thread;
//! [`Cancel`] stops it from any other.

#![warn(missing_docs)]

mod batch;
mod encoding;
mod error;
mod filters;
mod job;
mod media;
mod originals;
mod output;
mod pauses;
mod peaks;
mod process;
mod render;
mod video;
mod video_cut;

pub use batch::{Converted, Original, Outcome, Progress, run};
pub use error::Error;
pub use filters::{PREVIEW_VOLUME, preview_filters};
pub use job::{
    BITRATES, Channels, CutUse, Cuts, Effects, Entry, Format, Job, Noise, Originals, Output, Track,
};
pub use media::{AudioTrack, Cut, audio_tracks, between, parse_segments};
pub use pauses::{Speech, can_find_speech, find_speech};
pub use peaks::{Peaks, peaks, peaks_within};
pub use process::Cancel;
pub use video::{
    Brightness, ConvertedVideo, Crop, EncodedBy, Encoder, Fitting, FrameRate, Look, Loss, Picture,
    PictureCodec, PictureEffect, PictureEncoding, Quality, SizeLimit, Sound, SoundCodec,
    SoundEncoding, Speed, Subtitles, Turn, VideoEntry, VideoFormat, VideoJob, VideoOutput,
    VideoSource, convert_videos,
};
pub use video_cut::{Ends, LeftOut, Obstacle, VideoCut, plan_video_cut};
