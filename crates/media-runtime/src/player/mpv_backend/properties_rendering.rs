//! Rendering & GPU: hardware decoding, GPU API, ICC color management,
//! render context, sharpen, deband, auto-window-resize, screensaver, render profiles.

use log::info;

use super::MpvBackend;
use big_mpv_render::{MpvPropertyValue, render_profile_properties};

impl MpvBackend {
    /// Profiles: `"default"` (lean/fast: bilinear, audio sync),
    /// `"balanced"` (lanczos, correct-downscaling),
    /// `"high-quality"` (ewa_lanczossharp, display-resample, interpolation).
    /// The ids [`Self::apply_render_profile`] knows, lightest first.
    pub const RENDER_PROFILES: [&str; 3] = big_mpv_render::RENDER_PROFILE_IDS;

    pub fn apply_render_profile(&self, profile: &str) {
        info!("Applying render profile: {profile}");
        self.with_mpv(|m| {
            for property in render_profile_properties(profile) {
                match property.value {
                    MpvPropertyValue::Text(value) => {
                        m.set_property_logged(property.name, value.to_string());
                    }
                    MpvPropertyValue::Bool(value) => {
                        m.set_property_logged(property.name, value);
                    }
                }
            }
        });
    }

    /// Whether the render profile named `profile` turns [`Self::deband`] on.
    #[must_use]
    pub fn profile_debands(profile: &str) -> bool {
        render_profile_properties(profile).iter().any(|property| {
            property.name == "deband" && property.value == MpvPropertyValue::Text("yes")
        })
    }

    pub fn set_hwdec(&self, mode: &str) {
        let mode = match self.drawing_gpu_decoders.get() {
            // Drawing in software, the CPU decodes too.
            Some(&"no") => "no",
            Some(decoders) if mode == "auto-safe" => decoders,
            _ => mode,
        };
        self.with_mpv(|m| {
            let mut filters = self
                .hwdec_before_filters
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let effective = if let Some(filters) = filters.as_mut() {
                *filters = mode.to_string();
                super::filters::software_hwdec(mode)
            } else {
                mode.to_string()
            };
            m.set_property_logged("hwdec", effective);
        });
    }

    pub fn get_hwdec(&self) -> String {
        self.with_mpv(|m| {
            self.hwdec_before_filters
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_ref()
                .map_or_else(
                    || m.get_property::<String>("hwdec").unwrap_or_default(),
                    Clone::clone,
                )
        })
    }

    /// Whether the open address is a web page yt-dlp found the video of: its
    /// hook then opens another address in the page's place.
    pub fn plays_web_page(&self) -> bool {
        self.with_mpv(|m| {
            let opened = m.get_property::<String>("stream-open-filename").ok();
            opened.is_some() && opened != m.get_property::<String>("path").ok()
        })
    }

    /// The `ytdl-format` in use, empty for yt-dlp's own choice.
    pub fn ytdl_format(&self) -> String {
        self.get_property_string("ytdl-format")
    }

    /// Takes effect when a page opens, never on the one that plays.
    pub fn set_ytdl_format(&self, format: &str) {
        self.with_mpv(|m| {
            m.set_property_logged("ytdl-format", format.to_string());
        });
    }

    pub fn sharpen(&self) -> f64 {
        self.get_property_f64("sharpen")
    }

    pub fn set_sharpen(&self, val: f64) {
        self.with_mpv(|m| {
            m.set_property_logged("sharpen", val);
        });
    }

    pub fn deband(&self) -> bool {
        self.get_property_bool("deband")
    }

    pub fn set_deband(&self, enable: bool) {
        self.with_mpv(|m| {
            m.set_property_logged("deband", if enable { "yes" } else { "no" });
        });
    }

    pub fn set_icc_profile(&self, path: &str) {
        self.with_mpv(|m| {
            m.set_property_logged("icc-profile", path.to_string());
        });
    }

    pub fn set_icc_intent(&self, intent: i64) {
        self.with_mpv(|m| {
            m.set_property_logged("icc-3dlut-size", "64x64x64".to_string());
            m.set_property_logged("icc-intent", intent);
        });
    }

    /// Advanced control requires servicing every update callback on the render
    /// thread, with its GL context current. It does not enable shaders.
    ///
    /// # Safety
    /// `wl_display`, when present, must be a live Wayland display for the entire
    /// render-context lifetime. The creation GL context must be current for
    /// render API calls and teardown. A raw native pointer cannot be accepted
    /// through a safe API merely because the mpv handle itself is retained.
    ///
    /// # Errors
    ///
    /// mpv cannot create the OpenGL render context.
    pub unsafe fn create_fast_render_context_with_wayland_display(
        self: &std::sync::Arc<Self>,
        wl_display: Option<*mut std::ffi::c_void>,
        advanced_control: bool,
    ) -> crate::error::Result<super::fast_render::FastRenderContext> {
        // SAFETY: the caller has the creation GL context current.
        let driver = unsafe { super::fast_render::current_gl_driver() };
        let (interop, decoders) = decoding_on(&driver.vendor, &driver.renderer);
        // One line per render context: the driver a bug report needs.
        info!(
            "video: GL {} / {}, hwdec interop {interop}",
            driver.vendor, driver.renderer
        );
        self.with_mpv(|m| {
            m.set_property_logged("gpu-hwdec-interop", interop.to_string());
            // `vaapi-copy` otherwise opens the first GPU of the machine.
            if interop == "vaapi"
                && let Some(node) = super::egl_dmabuf::current_render_node()
                && let Ok(node) = node.into_string()
            {
                m.set_property_logged("vaapi-device", node);
            }
        });
        let _ = self.drawing_gpu_decoders.set(decoders);
        self.set_hwdec(&self.get_hwdec());
        // SAFETY: with_owner retains this backend until after the C render
        // context is freed. The caller provides the current GL/display context.
        unsafe {
            super::fast_render::FastRenderContext::new_with_wayland_display(
                self.raw_mpv_handle,
                wl_display,
                advanced_control,
            )
        }
        .map(|context| context.with_owner(std::sync::Arc::clone(self)))
    }

    /// Software fallback, retaining the C mpv handle for the context lifetime.
    ///
    /// # Errors
    ///
    /// mpv cannot create the software render context.
    pub fn create_sw_render_context(
        self: &std::sync::Arc<Self>,
    ) -> crate::error::Result<super::fast_render::SwRenderContext> {
        // SAFETY: the returned context owns a strong backend reference.
        unsafe { super::fast_render::SwRenderContext::new(self.raw_mpv_handle) }
            .map(|context| context.with_owner(std::sync::Arc::clone(self)))
    }
}

/// The hwdec interop mpv loads and the decoders it tries for a GL context of
/// `vendor` and `renderer`: those of the GPU that draws. Another GPU's would
/// keep a hybrid laptop's NVIDIA card awake and copy each frame between cards.
/// A software GL has none.
fn decoding_on(vendor: &str, renderer: &str) -> (&'static str, &'static str) {
    let lowercase = renderer.to_ascii_lowercase();
    if ["llvmpipe", "softpipe", "software"]
        .iter()
        .any(|name| lowercase.contains(name))
    {
        ("no", "no")
    } else if super::fast_render::is_proprietary_nvidia(vendor, renderer) {
        ("cuda", "nvdec,nvdec-copy")
    } else if vendor.is_empty() {
        ("auto", "auto-safe")
    } else {
        ("vaapi", "vaapi,vaapi-copy")
    }
}

#[cfg(test)]
mod decoding_tests {
    use super::decoding_on;

    #[test]
    fn decoding_follows_drawing_gpu() {
        let nvidia = ("cuda", "nvdec,nvdec-copy");
        let mesa = ("vaapi", "vaapi,vaapi-copy");
        for (vendor, renderer, expected) in [
            (
                "NVIDIA Corporation",
                "NVIDIA GeForce GTX 1050 Ti/PCIe/SSE2",
                nvidia,
            ),
            ("Intel", "Mesa Intel(R) HD Graphics 630 (KBL GT2)", mesa),
            ("AMD", "AMD Radeon Graphics (radeonsi, renoir)", mesa),
            ("Mesa", "llvmpipe (LLVM 23.1.4, 256 bits)", ("no", "no")),
            (
                "Mesa",
                "zink Vulkan 1.4(NVIDIA GeForce GTX 1660 Ti (NVIDIA_PROPRIETARY))",
                nvidia,
            ),
            ("", "", ("auto", "auto-safe")),
        ] {
            assert_eq!(decoding_on(vendor, renderer), expected, "{renderer}");
        }
    }

    #[test]
    #[cfg(not(miri))]
    fn automatic_choice_becomes_the_decoders_of_the_drawing_gpu() {
        let (sender, _events) = async_channel::unbounded();
        let backend = super::MpvBackend::new_audio_only_with_output(sender, "").unwrap();
        backend
            .drawing_gpu_decoders
            .set("vaapi,vaapi-copy")
            .unwrap();
        for (chosen, decoders) in [
            ("auto-safe", "vaapi,vaapi-copy"),
            ("nvdec-copy", "nvdec-copy"),
            ("no", "no"),
        ] {
            backend.set_hwdec(chosen);
            assert_eq!(backend.get_hwdec(), decoders, "{chosen}");
        }
    }
}
