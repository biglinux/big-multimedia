use log::debug;

use crate::player::mpv_backend::MpvBackend;
use crate::player::mpv_backend::backend::MpvClient;

/// The formats mpv's renderer can recolor: it applies saturation and hue to
/// YUV frames only, and RGB effects (colortemperature, curves) hand it RGB.
/// A frame already in one of them passes through unconverted.
const YUV_OUT_FORMATS: &str = "yuv420p|yuvj420p|nv12|yuv422p|yuvj422p|yuv444p|yuvj444p|\
yuv420p10le|p010le|yuv422p10le|yuv444p10le|yuv444p16le";

pub(in crate::player::mpv_backend) fn software_hwdec(preference: &str) -> String {
    preference
        .split(',')
        .map(|mode| match mode {
            "no" | "auto-copy" | "auto-copy-safe" | "auto-copy-unsafe" => mode.to_string(),
            "auto" | "auto-safe" => "auto-copy".to_string(),
            "auto-unsafe" => "auto-copy-unsafe".to_string(),
            mode if mode.ends_with("-copy") => mode.to_string(),
            mode => format!("{mode}-copy"),
        })
        .collect::<Vec<_>>()
        .join(",")
}

impl MpvBackend {
    /// The `vf` label of the format filter kept last while another software
    /// effect runs, so saturation and hue still reach the picture.
    pub const YUV_OUT_VF_LABEL: &str = "big-yuv-out";

    pub fn vf_append(&self, label: &str, filter: &str) {
        self.update_video_filters("add", &format!("@{label}:lavfi=[{filter}]"));
    }

    /// Put back one entry exactly as `get_vf` listed it (label and all).
    pub fn vf_add_entry(&self, entry: &str) {
        self.update_video_filters("add", entry);
    }

    pub fn vf_remove(&self, label: &str) {
        self.update_video_filters("remove", &format!("@{label}"));
    }

    pub fn get_vf(&self) -> String {
        self.with_mpv(|mpv| mpv.get_property::<String>("vf").unwrap_or_default())
    }

    fn update_video_filters(&self, operation: &str, value: &str) {
        self.with_mpv(|mpv| {
            let mut preference = self
                .hwdec_before_filters
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let starting = preference.is_none() && operation != "remove" && !value.is_empty();
            if starting {
                let original = mpv
                    .get_property::<String>("hwdec")
                    .unwrap_or_else(|_| "no".into());
                // Software effects need CPU-addressable frames, not CPU decoding.
                if mpv
                    .set_property("hwdec", software_hwdec(&original))
                    .is_err()
                {
                    return;
                }
                *preference = Some(original);
            }
            let result = mpv.command("vf", &[operation, value]);
            debug!("[VF] {operation}: {result:?}");
            keep_yuv_out_last(mpv);
            // The source-colors format filter needs no CPU frames, so only
            // a remaining lavfi filter keeps the copying decoder.
            let empty = mpv
                .get_property::<String>("vf")
                .is_ok_and(|vf| !vf.contains("lavfi"));
            if (empty || (result.is_err() && starting))
                && let Some(original) = preference.take()
            {
                mpv.set_property_logged("hwdec", original);
            }
        });
    }
}

/// Puts the [`MpvBackend::YUV_OUT_VF_LABEL`] filter last while another lavfi
/// filter runs, and takes it out once none does.
fn keep_yuv_out_last(mpv: &MpvClient) {
    let Ok(vf) = mpv.get_property::<String>("vf") else {
        return;
    };
    let label = MpvBackend::YUV_OUT_VF_LABEL;
    let present = vf.contains(&format!("@{label}:"));
    let others = vf.matches("lavfi").count() > usize::from(present);
    // Every entry the player adds carries a label, so the last `@` opens the
    // last entry.
    let last = vf
        .rsplit_once('@')
        .is_some_and(|(_, entry)| entry.starts_with(&format!("{label}:")));
    if present && !(others && last) {
        let result = mpv.command("vf", &["remove", &format!("@{label}")]);
        debug!("[VF] remove {label}: {result:?}");
    }
    if others && !last {
        let entry = format!("@{label}:lavfi=[format=pix_fmts={YUV_OUT_FORMATS}]");
        let result = mpv.command("vf", &["add", &entry]);
        debug!("[VF] add {label}: {result:?}");
    }
}

// The flip it adds is the video player's.
#[cfg(test)]
#[cfg(all(not(miri), feature = "video"))]
mod tests {
    use super::MpvBackend;

    #[test]
    fn yuv_filter_follows_effects() {
        let (sender, _events) = async_channel::unbounded();
        let backend = MpvBackend::new_audio_only_with_output(sender, "").unwrap();
        let yuv = format!("@{}:", MpvBackend::YUV_OUT_VF_LABEL);
        backend.vf_append("warm", "colortemperature=temperature=4000");
        backend.set_video_flip(true, false);
        let vf = backend.get_vf();
        assert_eq!(vf.matches(&yuv).count(), 1, "{vf}");
        assert!(vf.find(&yuv) > vf.find(MpvBackend::FLIP_VF_LABEL), "{vf}");
        backend.vf_remove("warm");
        backend.set_video_flip(false, false);
        assert_eq!(backend.get_vf(), "");
    }
}
