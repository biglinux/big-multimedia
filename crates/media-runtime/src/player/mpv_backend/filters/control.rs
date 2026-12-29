//! Reads and changes the picture's filters of a running mpv, and keeps them in
//! the order the converter uses.

use log::debug;

use crate::player::mpv_backend::MpvBackend;
use crate::player::mpv_backend::backend::MpvClient;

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
    /// Gives frames in formats mpv's renderer can recolor: it applies saturation
    /// and hue to YUV frames only, and RGB effects (colortemperature, curves)
    /// hand it RGB. A frame already in one of them passes through unconverted.
    ///
    /// The matrices keep FFmpeg from making YUV by BT.601 without a word of it,
    /// which mpv would show by BT.709 in a high definition video.
    pub const YUV_OUT_GRAPH: &str = "format=pix_fmts=yuv420p|yuvj420p|nv12|yuv422p|yuvj422p|\
        yuv444p|yuvj444p|yuv420p10le|p010le|yuv422p10le|yuv444p10le|yuv444p16le:\
        color_spaces=bt709|smpte170m|bt470bg|bt2020nc|bt2020c|smpte240m|fcc|ycgco|smpte2085|\
        chroma-derived-nc|chroma-derived-c|ictcp|ipt-c2|ycgco-re|ycgco-ro";
    /// The `vf` label of the format filter kept last while another software
    /// effect runs, so saturation and hue still reach the picture.
    pub const YUV_OUT_VF_LABEL: &str = "big-yuv-out";
    /// The `vf` label of the color temperature the picture page sets.
    pub const TEMPERATURE_VF_LABEL: &str = "colortemp";
    /// The `vf` label of the editor's file with a table of colors.
    pub const TABLE_VF_LABEL: &str = "color-table";
    /// The `vf` label of what the editor hides in the picture. No effect may
    /// change it, and it is where the frame has it before a flip.
    pub const COVERS_VF_LABEL: &str = "covers";

    pub fn vf_append(&self, label: &str, filter: &str) {
        // Told its length, mpv takes it as it is, brackets and all.
        let entry = format!("@{label}:lavfi=graph=%{}%{filter}", filter.len());
        self.update_video_filters("add", &entry);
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
            order_video_filters(mpv);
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

/// mpv's `vf` property split into its entries. A graph comes either as
/// `%N%` followed by N bytes taken as they are, or in balanced brackets that
/// quote everything inside them; a comma inside either belongs to the graph.
#[must_use]
pub fn vf_entries(vf: &str) -> Vec<&str> {
    let bytes = vf.as_bytes();
    let (mut entries, mut start, mut depth, mut i) = (Vec::new(), 0, 0_usize, 0);
    while i < bytes.len() {
        match bytes[i] {
            b'%' if depth == 0 => {
                let digits = bytes[i + 1..]
                    .iter()
                    .take_while(|b| b.is_ascii_digit())
                    .count();
                let close = i + 1 + digits;
                if digits > 0 && bytes.get(close) == Some(&b'%') {
                    let length: usize = vf[i + 1..close].parse().unwrap_or(0);
                    i = (close + 1).saturating_add(length).min(bytes.len());
                    continue;
                }
            }
            b'[' => depth += 1,
            b']' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                entries.push(&vf[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if start < vf.len() {
        entries.push(&vf[start..]);
    }
    entries
}

/// The label of one entry of mpv's `vf`, `None` when it has none.
#[must_use]
pub fn vf_label(entry: &str) -> Option<&str> {
    entry.strip_prefix('@')?.split(':').next()
}

/// Puts the filters in the order Big Video Converter runs them (source colors,
/// effects as they were turned on, temperature, color table, covers, flip, turn), so a
/// saved video looks as it does here, with the [`MpvBackend::YUV_OUT_VF_LABEL`] filter last while
/// another lavfi filter runs.
pub(in crate::player::mpv_backend) fn order_video_filters(mpv: &MpvClient) {
    let Ok(vf) = mpv.get_property::<String>("vf") else {
        return;
    };
    let entries = vf_entries(&vf);
    let new_yuv = format!(
        "@{}:lavfi=[{}]",
        MpvBackend::YUV_OUT_VF_LABEL,
        MpvBackend::YUV_OUT_GRAPH
    );
    let (yuv, mut ordered): (Vec<&str>, Vec<&str>) = entries
        .iter()
        .partition(|entry| vf_label(entry) == Some(MpvBackend::YUV_OUT_VF_LABEL));
    ordered.sort_by_key(|entry| match vf_label(entry) {
        Some(MpvBackend::SOURCE_COLORS_VF_LABEL) => 0,
        Some(MpvBackend::TEMPERATURE_VF_LABEL) => 2,
        Some(MpvBackend::TABLE_VF_LABEL) => 3,
        Some(MpvBackend::COVERS_VF_LABEL) => 4,
        Some(MpvBackend::FLIP_VF_LABEL) => 5,
        Some(MpvBackend::TURN_VF_LABEL) => 6,
        _ => 1,
    });
    if ordered.iter().any(|entry| entry.contains("lavfi")) {
        ordered.push(yuv.first().copied().unwrap_or(&new_yuv));
    }
    if ordered != entries {
        let result = mpv.command("vf", &["set", &ordered.join(",")]);
        debug!("[VF] set {ordered:?}: {result:?}");
    }
}

#[cfg(test)]
#[cfg(not(miri))]
mod tests {
    use super::{MpvBackend, vf_entries, vf_label};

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

    /// Oracle: the order Big Video Converter's `docs/player-job.md` gives.
    #[test]
    fn filters_run_in_converter_order() {
        let (sender, _events) = async_channel::unbounded();
        let backend = MpvBackend::new_audio_only_with_output(sender, "").unwrap();
        backend.set_video_flip(true, false);
        backend.vf_append(
            MpvBackend::TEMPERATURE_VF_LABEL,
            "colortemperature=temperature=3000",
        );
        backend.vf_append("vignette", "vignette");
        backend.vf_append("monochrome", "monochrome");
        backend.set_source_colors("sdr");
        let vf = backend.get_vf();
        let labels: Vec<_> = vf_entries(&vf).into_iter().filter_map(vf_label).collect();
        assert_eq!(
            labels,
            [
                MpvBackend::SOURCE_COLORS_VF_LABEL,
                "vignette",
                "monochrome",
                MpvBackend::TEMPERATURE_VF_LABEL,
                MpvBackend::FLIP_VF_LABEL,
                MpvBackend::YUV_OUT_VF_LABEL,
            ]
        );
    }
}
