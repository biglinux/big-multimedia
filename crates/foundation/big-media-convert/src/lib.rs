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
mod process;
mod render;

pub use batch::{Converted, Original, Outcome, Progress, run};
pub use error::Error;
pub use job::{
    BITRATES, Channels, CutUse, Cuts, Effects, Entry, Format, Job, Noise, Originals, Output, Track,
};
pub use media::{AudioTrack, Cut, audio_tracks, parse_segments};
pub use process::Cancel;
