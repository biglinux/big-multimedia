//! Pictures laid over a video for a time, such as the words of a title.

use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};

use big_media_engines::media_files::extension;
use serde::{Deserialize, Serialize};

use super::source::Range;
use crate::error::Result;
use crate::filters::invalid;
use crate::media::Cut;

/// How far an overlay may reach, in sides of the picture under it.
const MOST: f64 = 4.0;
/// Times this near are one, rounded differently.
const SAME: f64 = 0.002;

/// A picture over that of a video. Where it is transparent, the video shows.
/// The original of a video that has one is never removed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Overlay {
    /// Absolute path of the picture.
    #[serde(with = "crate::paths")]
    pub path: PathBuf,
    /// When it shows, in seconds of the clip before anything is cut out of it.
    pub shown: Cut,
    /// Where its left edge is, as a part of the width of the new picture.
    pub left: f64,
    /// Where its top edge is, as a part of the height.
    pub top: f64,
    /// Its width, as a part of that of the new picture.
    pub width: f64,
    /// Its height, as a part of that of the new picture.
    pub height: f64,
}

/// The picture that overlays go on.
#[derive(Debug, Clone, Copy)]
pub(super) struct Under<'a> {
    pub(super) size: (u32, u32),
    /// FFmpeg's name of its pixels.
    pub(super) pixels: &'static str,
    /// And of the matrix of its colors.
    pub(super) matrix: &'a str,
    pub(super) range: Range,
}

impl Overlay {
    pub(super) fn check(&self) -> Result<()> {
        let is_place = |share: f64| (-MOST..=MOST).contains(&share);
        let is_side = |share: f64| share > 0.0 && share <= MOST;
        let is_valid = self.shown.is_valid()
            && is_place(self.left)
            && is_place(self.top)
            && is_side(self.width)
            && is_side(self.height);
        if is_valid { Ok(()) } else { Err(invalid()) }
    }

    /// Its copy in the folder FFmpeg runs in, where no letter of its path can
    /// mean something in a filter.
    fn name(&self, number: usize) -> String {
        let kind = extension(&self.path);
        format!("over-{number}.{}", kind.as_deref().unwrap_or("png"))
    }

    /// The filters that lay it on what `[under]` names, during `times`.
    fn filter(&self, number: usize, under: &Under<'_>, times: &[Cut]) -> String {
        let (width, height) = (f64::from(under.size.0), f64::from(under.size.1));
        let side = |share: f64, of: f64| (share * of).round().max(1.0);
        let mut enable = String::new();
        for Cut { start, stop } in times {
            let plus = if enable.is_empty() { "" } else { "+" };
            let _ = write!(enable, "{plus}gte(t,{start:.6})*lt(t,{stop:.6})");
        }
        // White as bright as paper in the light around, not as the sun.
        let level = match under.range {
            Range::Standard => None,
            Range::Pq => Some(0.58),
            Range::Hlg => Some(0.75),
        };
        let level = level.map_or_else(String::new, |level| {
            format!("colorchannelmixer=rr={level}:gg={level}:bb={level},")
        });
        let (transparent, together) = match under.pixels {
            "yuva444p10le" => ("yuva444p10le", "yuv444p10"),
            "yuv422p10le" => ("yuva422p10le", "yuv422p10"),
            "yuv420p10le" => ("yuva420p10le", "yuv420p10"),
            _ => ("yuva420p", "yuv420"),
        };
        format!(
            "[under{number}];movie={},{level}scale={}:{}:flags=lanczos:out_color_matrix={},\
             format={transparent}[over{number}];[under{number}][over{number}]\
             overlay={}:{}:format={together}:enable='{enable}'",
            self.name(number),
            side(self.width, width),
            side(self.height, height),
            under.matrix,
            (self.left * width).round(),
            (self.top * height).round(),
        )
    }
}

/// Copy `overlays` to where [`laid`] finds them in `folder`.
pub(super) fn place(overlays: &[Overlay], folder: &Path) -> io::Result<()> {
    for (number, overlay) in overlays.iter().enumerate() {
        std::fs::copy(&overlay.path, folder.join(overlay.name(number)))?;
    }
    Ok(())
}

/// The filters that lay `overlays`, in order, on a picture that shows `parts` of
/// its clip, or all of it. `None` where it shows no moment that has any.
pub(super) fn laid(overlays: &[Overlay], under: &Under<'_>, parts: &[Cut]) -> Option<String> {
    let mut filters = String::new();
    for (number, overlay) in overlays.iter().enumerate() {
        let times = times_of(overlay.shown, parts);
        if times.is_empty() {
            continue;
        }
        if filters.is_empty() {
            // With no name for them, both would meet in the colors of a screen.
            let Under { pixels, matrix, .. } = under;
            let _ = write!(
                filters,
                "setparams=colorspace={matrix},scale=out_color_matrix={matrix},format={pixels}"
            );
        }
        filters.push_str(&overlay.filter(number, under, &times));
    }
    (!filters.is_empty()).then_some(filters)
}

/// When a picture made of `parts` of a clip, or of all of it, shows what the
/// clip does during `shown`.
fn times_of(shown: Cut, parts: &[Cut]) -> Vec<Cut> {
    if parts.is_empty() {
        return vec![shown];
    }
    let mut times: Vec<Cut> = Vec::new();
    let mut before = 0.0;
    for part in parts {
        let start = before + (shown.start.max(part.start) - part.start);
        let stop = before + (shown.stop.min(part.stop) - part.start);
        before += part.seconds();
        if stop - start < SAME {
            continue;
        }
        match times.last_mut() {
            Some(last) if start - last.stop < SAME => last.stop = stop,
            _ => times.push(Cut { start, stop }),
        }
    }
    times
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cut(start: f64, stop: f64) -> Cut {
        Cut { start, stop }
    }

    #[test]
    fn what_is_cut_out_takes_its_time_along() {
        let shown = cut(2.0, 6.0);
        for (parts, times) in [
            (vec![], vec![cut(2.0, 6.0)]),
            (vec![cut(0.0, 3.0), cut(5.0, 9.0)], vec![cut(2.0, 4.0)]),
            (
                vec![cut(5.0, 7.0), cut(0.0, 3.0)],
                vec![cut(0.0, 1.0), cut(4.0, 5.0)],
            ),
            (vec![cut(6.0, 8.0)], vec![]),
        ] {
            assert_eq!(times_of(shown, &parts), times, "{parts:?}");
        }
    }
}
