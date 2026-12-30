//! Where the enlargement shaders of the package are.

use std::path::{Path, PathBuf};

use big_media_data::config::SHADERS_DIR;

/// Anime4K v4.0 mode A, best for 1080p to 4K, in the order mpv runs it.
pub const ANIME4K_SHADERS: [&str; 6] = [
    "Anime4K_Clamp_Highlights.glsl",
    "Anime4K_Restore_CNN_VL.glsl",
    "Anime4K_Upscale_CNN_x2_VL.glsl",
    "Anime4K_AutoDownscalePre_x2.glsl",
    "Anime4K_AutoDownscalePre_x4.glsl",
    "Anime4K_Upscale_CNN_x2_M.glsl",
];

pub fn fsr_shader() -> PathBuf {
    Path::new(SHADERS_DIR).join("FSR.glsl")
}

pub fn anime4k_dir() -> PathBuf {
    Path::new(SHADERS_DIR).join("anime4k")
}

// RAVU-Lite (bjin/mpv-prescalers, LGPL-3.0) is made of fragment shaders, which
// vo=libmpv runs; ArtCNN's compute shaders need vo=gpu-next.

pub fn ravu_dir() -> PathBuf {
    Path::new(SHADERS_DIR).join("ravu")
}

/// Only RAVU-Lite r4 ships: r2 and r3 gain too little over lanczos.
pub fn ravu_shader() -> Option<PathBuf> {
    let path = ravu_dir().join("ravu-lite-ar-r4.hook");
    if path.exists() {
        Some(path)
    } else {
        log::error!("RAVU shader missing: {}", path.display());
        None
    }
}
