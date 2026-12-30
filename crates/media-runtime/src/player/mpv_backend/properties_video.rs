//! Video adjustments: contrast, brightness, gamma, saturation, hue, zoom, pan, aspect,
//! rotate, flip, panscan, crop, deinterlace, sync, interpolation, HDR, tone mapping,
//! shaders.

use std::sync::atomic::Ordering;

use super::MpvBackend;

/// mpv's description of a video's frames, empty or 0 where it gives none.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct VideoParams {
    pub pixel_format: String,
    /// The surface's real format under hardware decoding.
    pub hw_pixel_format: String,
    pub colormatrix: String,
    pub primaries: String,
    /// The transfer function, which mpv calls gamma.
    pub gamma: String,
    pub width: f64,
}

/// The dimmest screen mpv takes, in nits.
pub const LEAST_TARGET_PEAK: i64 = 10;

impl MpvBackend {
    /// The frames the decoder produces (`video-dec-params`), as the file
    /// describes them.
    pub fn decoder_params(&self) -> VideoParams {
        self.read_video_params("video-dec-params")
    }

    /// The same with what the person told mpv of them (`video-params`), before
    /// its filters.
    pub fn output_params(&self) -> VideoParams {
        self.read_video_params("video-params")
    }

    fn read_video_params(&self, prefix: &str) -> VideoParams {
        self.with_mpv(|m| {
            let param = |key: &str| {
                m.get_property::<String>(&format!("{prefix}/{key}"))
                    .unwrap_or_default()
            };
            VideoParams {
                pixel_format: param("pixelformat"),
                hw_pixel_format: param("hw-pixelformat"),
                colormatrix: param("colormatrix"),
                primaries: param("primaries"),
                gamma: param("gamma"),
                width: m.get_property::<f64>(&format!("{prefix}/w")).unwrap_or(0.0),
            }
        })
    }

    /// The size of the decoded frames, and how many degrees clockwise the file
    /// says to turn them; the person's own turn is not in it.
    pub fn source_frame(&self) -> Option<(i64, i64, i64)> {
        self.with_mpv(|m| {
            let param = |key: &str| m.get_property::<i64>(&format!("video-dec-params/{key}"));
            let (width, height) = (param("w").ok()?, param("h").ok()?);
            Some((width, height, param("rotate").unwrap_or(0)))
        })
    }

    /// How much wider than tall a pixel of the decoded frames is shown.
    pub fn pixel_aspect(&self) -> f64 {
        let aspect = self.with_mpv(|m| m.get_property::<f64>("video-dec-params/par"));
        aspect.ok().filter(|aspect| *aspect > 0.0).unwrap_or(1.0)
    }

    /// The source video's size before scaling, when one is loaded.
    pub fn video_source_size(&self) -> Option<(i64, i64)> {
        self.with_mpv(|m| {
            let w = m.get_property::<i64>("width").ok()?;
            let h = m.get_property::<i64>("height").ok()?;
            (w > 0 && h > 0).then_some((w, h))
        })
    }

    /// The size the picture is drawn at in the window, borders left out;
    /// `None` before the first frame is drawn.
    pub fn video_display_size(&self) -> Option<(f64, f64)> {
        self.with_mpv(|m| {
            let get = |key: &str| m.get_property::<f64>(&format!("osd-dimensions/{key}")).ok();
            let width = get("w")? - get("ml")? - get("mr")?;
            let height = get("h")? - get("mt")? - get("mb")?;
            (width > 0.0 && height > 0.0).then_some((width, height))
        })
    }

    /// Frames per second after the video filters, 0 when unknown.
    pub fn estimated_fps(&self) -> f64 {
        self.get_property_f64("estimated-vf-fps")
    }

    /// Frames per second the file states, 0 when it states none.
    pub fn container_fps(&self) -> f64 {
        self.get_property_f64("container-fps")
    }

    /// The hardware decoder in use: `no` when decoding in software, empty
    /// without a video.
    pub fn hwdec_current(&self) -> String {
        self.get_property_string("hwdec-current")
    }

    pub fn set_contrast(&self, val: i64) {
        self.with_mpv(|m| {
            m.set_property_logged("contrast", val);
        });
    }
    pub fn set_brightness(&self, val: i64) {
        self.with_mpv(|m| {
            m.set_property_logged("brightness", val);
        });
    }
    pub fn set_gamma(&self, val: i64) {
        self.with_mpv(|m| {
            m.set_property_logged("gamma", val);
        });
    }
    pub fn set_saturation(&self, val: i64) {
        self.with_mpv(|m| {
            m.set_property_logged("saturation", val);
        });
    }
    pub fn set_hue(&self, val: i64) {
        self.with_mpv(|m| {
            m.set_property_logged("hue", val);
        });
    }
    pub fn get_contrast(&self) -> i64 {
        self.with_mpv(|m| m.get_property("contrast").unwrap_or(0))
    }
    pub fn get_brightness(&self) -> i64 {
        self.with_mpv(|m| m.get_property("brightness").unwrap_or(0))
    }
    pub fn get_gamma(&self) -> i64 {
        self.with_mpv(|m| m.get_property("gamma").unwrap_or(0))
    }
    pub fn get_saturation(&self) -> i64 {
        self.with_mpv(|m| m.get_property("saturation").unwrap_or(0))
    }
    pub fn get_hue(&self) -> i64 {
        self.with_mpv(|m| m.get_property("hue").unwrap_or(0))
    }

    pub fn set_video_zoom(&self, val: f64) {
        self.with_mpv(|m| {
            m.set_property_logged("video-zoom", val);
        });
    }

    /// Turn the picture of the file playing; the next one starts unturned.
    pub fn set_video_rotate(&self, degrees: i64) {
        self.with_mpv(|m| {
            m.set_property_logged("file-local-options/video-rotate", degrees);
        });
    }

    pub fn get_video_rotate(&self) -> i64 {
        self.with_mpv(|m| m.get_property("video-rotate").unwrap_or(0))
    }

    /// The `vf` label of the filter [`Self::set_video_flip`] owns.
    pub const FLIP_VF_LABEL: &str = "big-flip";

    pub fn set_video_flip(&self, hflip: bool, vflip: bool) {
        match (hflip, vflip) {
            (false, false) => self.vf_remove(Self::FLIP_VF_LABEL),
            (true, false) => self.vf_append(Self::FLIP_VF_LABEL, "hflip"),
            (false, true) => self.vf_append(Self::FLIP_VF_LABEL, "vflip"),
            (true, true) => self.vf_append(Self::FLIP_VF_LABEL, "hflip,vflip"),
        }
    }

    pub fn get_video_zoom(&self) -> f64 {
        self.with_mpv(|m| m.get_property("video-zoom").unwrap_or(0.0))
    }

    pub fn set_panscan(&self, val: f64) {
        self.with_mpv(|m| {
            m.set_property_logged("panscan", val);
        });
    }

    pub fn get_panscan(&self) -> f64 {
        self.with_mpv(|m| m.get_property::<f64>("panscan").unwrap_or(0.0))
    }

    /// Whether nothing is cut off the picture on the screen, whatever
    /// [`Self::set_video_crop`] asked for.
    pub fn shows_all(&self) -> bool {
        self.with_mpv(|m| {
            let param = |key: &str| m.get_property::<i64>(&format!("video-out-params/{key}"));
            matches!(
                (param("w"), param("h"), param("crop-w"), param("crop-h")),
                (Ok(width), Ok(height), Ok(shown_width), Ok(shown_height))
                    if (width, height) == (shown_width, shown_height)
            )
        })
    }

    pub fn video_crop(&self) -> String {
        self.get_property_string("video-crop")
    }

    /// Crop the picture of the file playing; the next one starts whole.
    pub fn set_video_crop(&self, crop: &str) {
        self.with_mpv(|m| {
            m.set_property_logged("file-local-options/video-crop", crop.to_string());
        });
    }

    pub fn deinterlace(&self) -> bool {
        self.get_property_bool("deinterlace")
    }

    /// The `vf` label of [`Self::turn_frames`].
    pub const TURN_VF_LABEL: &str = "turn";

    /// Turn the frames as the file and the person ask, for a picture drawn in
    /// memory: mpv leaves the turn to the drawing, and only OpenGL's does it.
    pub fn turn_frames(&self) {
        let degrees = self.with_mpv(|m| m.get_property::<i64>("video-out-params/rotate"));
        let Ok(degrees) = degrees else {
            return;
        };
        let graph = match degrees {
            90 => "transpose=clock",
            180 => "hflip,vflip",
            270 => "transpose=cclock",
            _ => "",
        };
        let vf = self.get_vf();
        let turned = super::filters::vf_entries(&vf)
            .into_iter()
            .find(|entry| super::filters::vf_label(entry) == Some(Self::TURN_VF_LABEL));
        match turned {
            None if graph.is_empty() => {}
            Some(entry) if !graph.is_empty() && entry.contains(graph) => {}
            Some(_) if graph.is_empty() => self.vf_remove(Self::TURN_VF_LABEL),
            _ => self.vf_append(Self::TURN_VF_LABEL, graph),
        }
    }

    /// Run `change`, which gives mpv another way to draw, and go on from the
    /// same place. mpv leaves the video track with the drawing, and a file
    /// with nothing else to play would be over.
    pub fn keep_video_through(&self, change: impl FnOnce()) {
        let track = self.get_property_string("vid");
        let place = self.get_position();
        let is_silent = matches!(self.get_property_string("aid").as_str(), "" | "no");
        let keep_open = self.get_property_string("keep-open");
        let was_loading = self.loading.swap(true, Ordering::Relaxed);
        self.with_mpv(|m| {
            m.set_property_logged("keep-open", "always");
            m.set_property_logged("vid", "no");
        });
        change();
        self.with_mpv(|m| {
            m.set_property_logged("vid", track);
            if is_silent && let Err(error) = m.command("seek", &[&place.to_string(), "absolute"]) {
                log::warn!("Cannot go back to {place} s: {error}");
            }
            m.set_property_logged("keep-open", keep_open);
        });
        if !was_loading {
            self.loading.store(false, Ordering::Relaxed);
        }
    }

    pub fn set_deinterlace(&self, enable: bool) {
        self.with_mpv(|m| {
            m.set_property_logged("deinterlace", if enable { "yes" } else { "no" });
        });
    }

    /// Read the picture's colors as `mode` says: "pq" (HDR10), "hlg" or
    /// "sdr"; anything else trusts the file. A recording can describe no
    /// colors at all (a DVB sample: nothing in the stream, nothing per
    /// frame), and its HDR then plays grey and washed out. mpv's own format
    /// filter only relabels the frames, so decoding stays on the GPU.
    pub const SOURCE_COLORS_VF_LABEL: &str = "source-colors";

    pub fn set_source_colors(&self, mode: &str) {
        let format = match mode {
            "pq" => "format=gamma=pq:primaries=bt.2020:colormatrix=bt.2020-ncl",
            "hlg" => "format=gamma=hlg:primaries=bt.2020:colormatrix=bt.2020-ncl",
            "sdr" => "format=gamma=bt.1886:primaries=bt.709:colormatrix=bt.709",
            _ => "",
        };
        self.with_mpv(|m| {
            let label = Self::SOURCE_COLORS_VF_LABEL;
            let _ = m.command("vf", &["remove", &format!("@{label}")]);
            if !format.is_empty() {
                let _ = m.command("vf", &["add", &format!("@{label}:{format}")]);
                super::filters::order_video_filters(m);
            }
        });
    }

    pub fn set_tone_mapping(&self, algo: &str) {
        self.with_mpv(|m| {
            m.set_property_logged("tone-mapping", algo.to_string());
        });
    }

    /// 0 is mpv's `auto`, which the option takes only as text; any other value
    /// is at least [`LEAST_TARGET_PEAK`].
    pub fn set_target_peak(&self, nits: i64) {
        let value = if nits == 0 {
            "auto".to_string()
        } else {
            nits.max(LEAST_TARGET_PEAK).to_string()
        };
        self.with_mpv(|m| {
            m.set_property_logged("target-peak", value);
        });
    }

    pub fn set_hdr_compute_peak(&self, enable: bool) {
        self.with_mpv(|m| {
            m.set_property_logged("hdr-compute-peak", enable);
        });
    }

    pub fn set_gamut_mapping_mode(&self, mode: &str) {
        self.with_mpv(|m| {
            m.set_property_logged("gamut-mapping-mode", mode.to_string());
        });
    }

    /// Show a high range video in the colors that `big_media_convert` gives it
    /// for a standard screen. Of the curves mpv has, these come nearest to it
    /// without a step in a smooth sky; a standard video shows as it is.
    pub fn show_as_converted(&self) {
        let (curve, peak) = match self.output_params().gamma.as_str() {
            "pq" => ("bt.2390", 203),
            "hlg" => ("hable", 150),
            _ => ("auto", 0),
        };
        self.set_tone_mapping(curve);
        self.set_target_peak(peak);
        self.set_hdr_compute_peak(false);
        self.set_gamut_mapping_mode("clip");
    }

    fn set_glsl_shaders(&self, shaders: &str) {
        log::info!("Setting glsl-shaders: {shaders:?}");
        self.with_mpv(|m| {
            if let Err(error) = m.set_property("glsl-shaders", shaders.to_string()) {
                log::error!("Failed to set glsl-shaders: {error}");
            }
        });
    }

    /// Replace the shaders with the files a person listed, separated by
    /// commas. mpv separates them by colons, which a list may also hold.
    pub fn set_custom_shaders(&self, files: &str) {
        self.set_glsl_shaders(&shader_list(files));
    }

    fn get_glsl_shaders(&self) -> String {
        self.with_mpv(|m| m.get_property::<String>("glsl-shaders").unwrap_or_default())
    }

    /// Colon-separated on Unix. No-op if already present.
    pub fn glsl_shader_append(&self, path: &str) {
        let current = self.get_glsl_shaders();
        let new = shader_list_append(&current, path);
        if new != current {
            self.set_glsl_shaders(&new);
        }
    }

    pub fn glsl_shader_remove_prefix(&self, prefix: &str) {
        let current = self.get_glsl_shaders();
        let new = shader_list_remove_prefix(&current, prefix);
        self.set_glsl_shaders(&new);
    }
}

fn shader_list(files: &str) -> String {
    let files: Vec<&str> = files
        .split(',')
        .map(str::trim)
        .filter(|file| !file.is_empty())
        .collect();
    files.join(":")
}

/// Append `path` to colon-separated list. No-op if already present.
pub(crate) fn shader_list_append(list: &str, path: &str) -> String {
    let paths: Vec<&str> = list.split(':').filter(|s| !s.is_empty()).collect();
    if paths.contains(&path) {
        return list.to_string();
    }
    let mut new_paths = paths;
    new_paths.push(path);
    new_paths.join(":")
}

pub(crate) fn shader_list_remove_prefix(list: &str, prefix: &str) -> String {
    list.split(':')
        .filter(|s| !s.is_empty() && !s.starts_with(prefix))
        .collect::<Vec<_>>()
        .join(":")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_to_empty_list() {
        assert_eq!(shader_list_append("", "/a.glsl"), "/a.glsl");
    }

    #[test]
    fn append_to_existing_list() {
        assert_eq!(shader_list_append("/a.glsl", "/b.glsl"), "/a.glsl:/b.glsl");
    }

    #[test]
    fn append_skips_duplicate_path() {
        let list = "/a.glsl:/b.glsl";
        assert_eq!(shader_list_append(list, "/a.glsl"), list);
    }

    #[test]
    fn append_keeps_existing_order() {
        let list = "/a.glsl:/b.glsl";
        assert_eq!(
            shader_list_append(list, "/c.glsl"),
            "/a.glsl:/b.glsl:/c.glsl"
        );
    }

    #[test]
    fn remove_prefix_drops_matching_paths() {
        let list = "/usr/share/shaders/fsr.glsl:/usr/share/shaders/cas.glsl:/home/user/my.glsl";
        assert_eq!(
            shader_list_remove_prefix(list, "/usr/share/shaders/"),
            "/home/user/my.glsl"
        );
    }

    #[test]
    fn remove_prefix_keeps_other_paths() {
        let list = "/a.glsl:/b.glsl";
        assert_eq!(
            shader_list_remove_prefix(list, "/nothing/"),
            "/a.glsl:/b.glsl"
        );
    }

    #[test]
    fn remove_prefix_can_empty_list() {
        let list = "/usr/a.glsl:/usr/b.glsl";
        assert_eq!(shader_list_remove_prefix(list, "/usr/"), "");
    }

    #[test]
    fn remove_prefix_on_empty_list() {
        assert_eq!(shader_list_remove_prefix("", "/prefix/"), "");
    }

    #[test]
    fn empty_prefix_removes_all_shaders() {
        assert_eq!(shader_list_remove_prefix("/a.glsl:/b.glsl", ""), "");
    }
}

#[cfg(test)]
#[cfg(not(miri))]
mod flip_tests {
    use super::MpvBackend;

    #[test]
    fn flip_preserves_other_filters_and_hardware_preference() {
        let (sender, _events) = async_channel::unbounded();
        let backend = MpvBackend::new_audio_only_with_output(sender, "").unwrap();
        for preference in ["no", "auto-safe", "nvdec-copy"] {
            backend.set_hwdec(preference);
            let expected = backend.get_hwdec();
            backend.vf_append("picture", "eq=contrast=1.2");
            for (horizontal, vertical) in
                [(true, false), (true, true), (false, true), (false, false)]
            {
                backend.set_video_flip(horizontal, vertical);
                let filters = backend.get_vf();
                assert!(filters.contains("picture"), "lost contrast: {filters}");
                assert_eq!(filters.contains("hflip"), horizontal, "{filters}");
                assert_eq!(filters.contains("vflip"), vertical, "{filters}");
                assert_eq!(backend.get_hwdec(), expected);
            }
            backend.vf_remove("picture");
            assert_eq!(backend.get_hwdec(), expected);
            assert_eq!(backend.get_vf(), "");
        }
    }
    #[test]
    fn hardware_choice_changed_during_effects_survives_removal() {
        let (sender, _events) = async_channel::unbounded();
        let backend = MpvBackend::new_audio_only_with_output(sender, "").unwrap();
        backend.set_hwdec("auto-safe");
        backend.vf_append("effect", "hflip");
        assert_eq!(
            backend.with_mpv(|mpv| mpv.get_property::<String>("hwdec").unwrap()),
            "auto-copy"
        );
        backend.set_hwdec("no");
        backend.vf_remove("effect");
        assert_eq!(backend.get_hwdec(), "no");
    }
}
