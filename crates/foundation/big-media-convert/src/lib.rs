// SPDX-License-Identifier: MIT
//! Conversion engine of the BigLinux media converters: what a conversion is
//! ([`Job`]) and running it ([`run`]) with FFmpeg as a separate process.
//!
//! It knows nothing of GTK. [`run`] blocks, so call it from a worker thread;
//! [`Cancel`] stops it from any other. A window asks a [`Converter`] instead,
//! which runs the job in a program of its own.
//!
//! - `job`, `news`, `error`: what is asked, what is told while it runs, and why it
//!   failed.
//! - `apart`: runs a job in `big-media-converter`, and that program's side of it.
//! - `batch`: converts the files of a sound job, several at once.
//! - `encoding`, `filters`, `render`: FFmpeg's arguments for a sound file, and the run
//!   that writes it.
//! - `video`: everything about video; its own folder lists the parts.
//! - `video_cut`: saves segments of a video, encoding only around each cut.
//! - `media`, `sequence`, `added`: what a source holds, sources read as one, sound mixed
//!   in.
//! - `pauses`, `peaks`: finds speech, and measures the levels a waveform shows.
//! - `output`, `originals`, `copy`: names and publishes the new files, removes the
//!   sources, copies to a drive.
//! - `process`, `paths`: child processes, and paths that are not UTF-8.

#![warn(missing_docs)]

mod added;
mod apart;
mod batch;
mod copy;
mod encoding;
mod error;
mod filters;
mod job;
mod media;
mod news;
mod originals;
mod output;
mod paths;
mod pauses;
mod peaks;
mod process;
mod render;
mod sequence;
mod video;
mod video_cut;

pub use apart::{Answer, Call, Converter, Request, Running, TAKES_REQUEST};
pub use batch::{Converted, Original, Outcome, run};
pub use copy::copy_files;
pub use error::Error;
pub use filters::{PREVIEW_VOLUME, preview_filters};
pub use job::{
    BITRATES, Channels, CutUse, Cuts, Effects, Entry, Format, Job, Noise, Originals, Output, Track,
};
pub use media::{AudioTrack, Cut, audio_tracks, between, parse_segments};
pub use news::{News, Pace, Progress};
pub use pauses::{Speech, can_find_speech, find_speech};
pub use peaks::{Peaks, peaks};
pub use process::Cancel;
pub use video::{
    About, Brightness, CardMaker, Clip, ConvertedVideo, Cover, Crop, EncodedBy, Encoder, Estimate,
    FfmpegOptions, Fill, Film, Fitting, FrameRate, Look, Loss, Music, NewPicture, Outlook, Overlay,
    OverlayKind, Picture, PictureCodec, PictureEffect, PictureEncoding, Place, Preset, PresetAudio,
    PresetVideo, Quality, Removal, SizeLimit, Sound, SoundCodec, SoundEncoding, Speed,
    SubtitleTrack, Subtitles, Turn, VideoCard, VideoEntry, VideoFormat, VideoJob, VideoOutput,
    VideoSource, check_table, convert_videos, cover_filters, estimate_videos, names, preset_text,
    remove_sources, renamed_preset, table_filters, video_cards,
};
pub use video_cut::{Ends, LeftOut, Obstacle, VideoCut, plan_video_cut};
