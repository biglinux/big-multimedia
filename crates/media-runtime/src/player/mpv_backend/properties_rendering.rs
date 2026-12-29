//! Rendering & GPU: hardware decoding, GPU API, ICC color management,
//! render context, sharpen, deband, auto-window-resize, screensaver, render profiles.

use big_mpv_render::{MpvPropertyValue, render_profile_properties};
use log::info;

use super::MpvBackend;

/// What a person can turn on that only mpv's OpenGL drawing does.
pub(super) const GL_ONLY: [&str; 9] = [
    "brightness",
    "contrast",
    "saturation",
    "gamma",
    "hue",
    "sharpen",
    "deband",
    "glsl-shaders",
    "icc-profile",
];

impl MpvBackend {
    /// The ids [`Self::apply_render_profile`] knows, lightest first.
    pub const RENDER_PROFILES: [&str; 3] = big_mpv_render::RENDER_PROFILE_IDS;

    /// `"default"` (lean/fast: bilinear, audio sync), `"balanced"` (lanczos,
    /// correct-downscaling) or `"high-quality"` (ewa_lanczossharp,
    /// display-resample, interpolation).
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

    /// Decode on the processor whatever the settings say, where it also draws.
    pub fn decode_on_processor(&self) {
        let _ = self.drawing_gpu_decoders.set("no");
        self.set_hwdec("no");
    }

    /// Whether the picture needs what mpv leaves out when it draws in memory:
    /// the controls of [`GL_ONLY`], a turned frame, or colors past those of a
    /// common screen.
    #[must_use]
    pub fn needs_gl(&self) -> bool {
        self.with_mpv(|m| {
            let property = |name: &str| m.get_property::<String>(name).unwrap_or_default();
            GL_ONLY.iter().any(|name| is_in_use(&property(name)))
                || is_in_use(&property("video-out-params/rotate"))
                || WIDE_COLORS.contains(&property("video-out-params/primaries").as_str())
                || WIDE_COLORS.contains(&property("video-out-params/gamma").as_str())
        })
    }

    /// The file that plays, once a picture of it has been on screen.
    #[must_use]
    pub fn shown_file(&self) -> Option<String> {
        self.drawing
            .is_shown
            .load(std::sync::atomic::Ordering::Relaxed)
            .then(|| self.get_property_string("path"))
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

    /// mpv's OpenGL render context for the current GL context.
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
    pub(super) unsafe fn create_fast_render_context_with_wayland_display(
        self: &std::sync::Arc<Self>,
        wl_display: Option<*mut std::ffi::c_void>,
    ) -> big_media_data::error::Result<super::fast_render::FastRenderContext> {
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
    ) -> big_media_data::error::Result<super::fast_render::SwRenderContext> {
        // SAFETY: the returned context owns a strong backend reference.
        unsafe { super::fast_render::SwRenderContext::new(self.raw_mpv_handle) }
            .map(|context| context.with_owner(std::sync::Arc::clone(self)))
    }
}

/// mpv's names for the primaries and the light of HDR and of wide colors.
const WIDE_COLORS: [&str; 5] = ["bt.2020", "display-p3", "dci-p3", "pq", "hlg"];

/// Whether `value`, one of mpv's as text, is anything but off.
fn is_in_use(value: &str) -> bool {
    !matches!(value, "" | "no") && value.parse::<f64>() != Ok(0.0)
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
    fn automatic_choice_becomes_decoders_of_drawing_gpu() {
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

#[cfg(test)]
#[cfg(not(miri))]
mod drawing_tests {
    use std::io::Write;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use super::super::fast_render::SwRenderContext;
    use super::super::software_frames::SoftwareFramePool;
    use super::super::{PlayerEvent, TargetSource};
    use super::MpvBackend;

    /// Twenty seconds without sound, dark on the left and light on the right.
    fn silent_video(directory: &std::path::Path) -> String {
        const WIDTH: usize = 64;
        const HEIGHT: usize = 32;
        let path = directory.join("silent.y4m");
        let mut file = std::io::BufWriter::new(std::fs::File::create(&path).unwrap());
        writeln!(file, "YUV4MPEG2 W{WIDTH} H{HEIGHT} F25:1 Ip A1:1 C420jpeg").unwrap();
        let row = [[40_u8; WIDTH / 2], [220; WIDTH / 2]].concat();
        let picture = [row.repeat(HEIGHT), vec![128; WIDTH * HEIGHT / 2]].concat();
        for _ in 0..500 {
            file.write_all(b"FRAME\n").unwrap();
            file.write_all(&picture).unwrap();
        }
        file.flush().unwrap();
        path.to_str().unwrap().to_owned()
    }

    fn until(what: &str, mut is_true: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !is_true() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// The light of `context`'s picture near its first and its last corner.
    fn corners(context: &SwRenderContext, width: usize, height: usize) -> (u8, u8) {
        let stride = width * 4;
        let (wake, _wakes) = async_channel::bounded(1);
        let pool = SoftwareFramePool::default();
        let frame = pool.acquire(stride * height, Arc::new(wake));
        let mut frame = frame.unwrap().unwrap();
        let (across, down) = (i32::try_from(width), i32::try_from(height));
        let drawn = context.render_into(frame.pixels_mut(), across.unwrap(), down.unwrap(), stride);
        assert!(drawn >= 0, "{drawn}");
        let last = (height - 5) * stride + (width - 5) * 4;
        (
            frame.pixels_mut()[4 * stride + 16],
            frame.pixels_mut()[last],
        )
    }

    /// The corners of an upright picture are both of one half each: the turn
    /// clockwise takes the left of [`silent_video`] to the top.
    #[test]
    fn turned_frame_is_drawn_upright() {
        let directory = tempfile::tempdir().unwrap();
        let (sender, _events) = async_channel::unbounded();
        let backend = Arc::new(MpvBackend::new(sender, "ao=null", "").unwrap());
        let context = backend.create_sw_render_context().unwrap();
        backend.load_file(&silent_video(directory.path()), TargetSource::Person);
        until("a picture", || {
            context.has_new_frame() && backend.shown_file().is_some()
        });
        assert!(!backend.needs_gl());
        backend.set_video_rotate(90);
        until("the turn", || backend.needs_gl());
        backend.turn_frames();
        until("a turned picture", || {
            let _ = context.has_new_frame();
            let (first, last) = corners(&context, 32, 64);
            first < 80 && last > 180
        });
        backend.turn_frames();
        assert_eq!(backend.get_vf().matches("transpose").count(), 1);
        backend.set_video_rotate(0);
        until("no turn", || !backend.needs_gl());
        backend.turn_frames();
        assert_eq!(backend.get_vf(), "");
    }

    #[test]
    fn silent_video_outlives_its_drawing() {
        let directory = tempfile::tempdir().unwrap();
        let (sender, events) = async_channel::unbounded();
        let backend = Arc::new(MpvBackend::new(sender, "ao=null", "").unwrap());
        let mut context = Some(backend.create_sw_render_context().unwrap());
        backend.load_file(&silent_video(directory.path()), TargetSource::Person);
        let draw = |context: &Option<SwRenderContext>| {
            let context = context.as_ref().unwrap();
            if context.has_new_frame() {
                corners(context, 64, 32);
            }
        };
        until("the first second", || {
            draw(&context);
            backend.get_position() > 1.0
        });
        backend.keep_video_through(|| {
            drop(context.take());
            context = Some(backend.create_sw_render_context().unwrap());
        });
        let mut places = Vec::new();
        until("the next second", || {
            draw(&context);
            places.push(backend.get_position());
            backend.get_position() > 2.0
        });
        let went_on = places.iter().find(|place| **place > 0.0);
        assert!(went_on.is_some_and(|place| *place > 0.9), "{places:?}");
        let ended = |event: &PlayerEvent| matches!(event, PlayerEvent::EndFile(_));
        assert!(!std::iter::from_fn(|| events.try_recv().ok()).any(|event| ended(&event)));
        assert_eq!(backend.get_property_string("keep-open"), "yes");
    }
}
