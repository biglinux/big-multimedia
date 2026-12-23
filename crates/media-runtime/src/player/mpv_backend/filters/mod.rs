//! Audio filter chain for the mpv backend: builder, runtime control, effect
//! definitions, and music-specific tuning.

mod chain;
mod control;
mod effects;
mod music;

pub use chain::build_audio_filter_chain;
#[cfg(feature = "video")]
pub(super) use control::{order_video_filters, software_hwdec};
pub use control::{vf_entries, vf_label};
