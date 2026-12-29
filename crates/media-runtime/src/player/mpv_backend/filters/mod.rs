//! mpv's filters: `chain` builds the audio chain from the effects of `effects`,
//! `music` tunes it for songs, and `control` reads and orders the filters of a
//! running player, the picture's included.

mod chain;
#[cfg(feature = "video")]
mod control;
mod effects;
mod music;

#[cfg(feature = "video")]
pub(super) use control::{order_video_filters, software_hwdec};
#[cfg(feature = "video")]
pub use control::{vf_entries, vf_label};
