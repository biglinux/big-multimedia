//! What the windows of the audio and video converters share: how a conversion
//! goes, and what there is to tell of each file.

#![warn(missing_docs)]

mod band;
mod details;
mod log;

pub use band::{Work, WorkBand};
pub use details::{Details, Told};
pub use log::Log;
