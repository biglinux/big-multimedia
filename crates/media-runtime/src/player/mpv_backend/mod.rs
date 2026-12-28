//! mpv backend: wraps the system libmpv C API for audio/video playback with render API integration.
//!
//! Provides `MpvBackend` which manages an mpv instance behind a mutex,
//! supporting property observation, audio filter chains, and OpenGL rendering.

mod backend;
mod screenshots;
pub use screenshots::{ScreenshotRequestError, ScreenshotResult};
mod types;

pub use backend::{MpvBackend, MpvError, SONG_SECONDS};
pub(crate) use types::AudioEffects;
pub use types::{
    AudioCacheProfile, AudioMetadata, EndReason, PlayerEvent, TargetSource, TrackMetadata,
    TrackStream,
};

#[cfg(feature = "video")]
mod dmabuf_feedback;
#[cfg(feature = "video")]
pub(crate) mod egl_dmabuf;
#[cfg(feature = "video")]
pub mod fast_render;
pub mod filters;
#[cfg(feature = "video")]
pub mod frame_layout;
#[cfg(feature = "video")]
pub mod gl_proc_address;
/// GPU-offloaded video renderer: DMA-BUF export (MESA) or GdkGLTexture
/// fallback → `GtkGraphicsOffload` → Wayland subsurface.
#[cfg(feature = "video")]
pub mod offload_renderer;
mod playback;
mod properties_core;
#[cfg(feature = "video")]
mod properties_rendering;
#[cfg(feature = "video")]
mod properties_subtitles;
#[cfg(feature = "video")]
mod properties_video;
#[cfg(feature = "video")]
pub use properties_video::{LEAST_TARGET_PEAK, VideoParams};
mod queued_loads;
#[cfg(feature = "video")]
pub mod shader_gen;
#[cfg(feature = "video")]
pub mod software_frames;
mod song_mix;
pub use song_mix::LEAST_SECONDS as LEAST_MIX_SECONDS;
#[cfg(feature = "video")]
pub mod video_surface;
