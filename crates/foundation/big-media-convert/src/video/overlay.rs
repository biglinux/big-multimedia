//! Pictures laid over a video for a time, such as the words of a title.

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
pub(super) const SAME: f64 = 0.002;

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

impl Under<'_> {
    /// The filters that bring the picture to the pixels and colors told here.
    /// With no name for these, both would meet in the colors of a screen.
    pub(super) fn ready(&self) -> String {
        let Self { pixels, matrix, .. } = self;
        format!("setparams=colorspace={matrix},scale=out_color_matrix={matrix},format={pixels}")
    }

    /// The pixels of what goes over it, and the name FFmpeg's `overlay` has for
    /// those that both meet in.
    pub(super) fn together(&self) -> (&'static str, &'static str) {
        match self.pixels {
            "gbrp" => ("gbrap", "gbrp"),
            "yuva444p10le" => ("yuva444p10le", "yuv444p10"),
            "yuv422p10le" => ("yuva422p10le", "yuv422p10"),
            "yuv420p10le" => ("yuva420p10le", "yuv420p10"),
            _ => ("yuva420p", "yuv420"),
        }
    }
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

    /// The filters that lay it on what `[under]` names, during `moments`.
    fn filter(&self, number: usize, under: &Under<'_>, moments: &[Moment]) -> String {
        let (width, height) = (f64::from(under.size.0), f64::from(under.size.1));
        let side = |share: f64, of: f64| (share * of).round().max(1.0);
        // White as bright as paper in the light around, not as the sun.
        let level = match under.range {
            Range::Standard => None,
            Range::Pq => Some(0.58),
            Range::Hlg => Some(0.75),
        };
        let level = level.map_or_else(String::new, |level| {
            format!("colorchannelmixer=rr={level}:gg={level}:bb={level},")
        });
        let (transparent, together) = under.together();
        format!(
            "[under{number}];movie={},{level}scale={}:{}:flags=lanczos:out_color_matrix={},\
             format={transparent}[over{number}];[under{number}][over{number}]\
             overlay={}:{}:format={together}:enable='{}'",
            self.name(number),
            side(self.width, width),
            side(self.height, height),
            under.matrix,
            (self.left * width).round(),
            (self.top * height).round(),
            enabled(moments),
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
        let moments = moments(overlay.shown, parts);
        if moments.is_empty() {
            continue;
        }
        if filters.is_empty() {
            filters = under.ready();
        }
        filters.push_str(&overlay.filter(number, under, &moments));
    }
    (!filters.is_empty()).then_some(filters)
}

/// Some time of what is made, all of one part of a clip.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Moment {
    pub(super) made: Cut,
    /// The second of the clip that it starts with.
    pub(super) from: f64,
}

/// When a picture made of `parts` of a clip, or of all of it, shows what the
/// clip does during `shown`.
pub(super) fn moments(shown: Cut, parts: &[Cut]) -> Vec<Moment> {
    if parts.is_empty() {
        return vec![Moment {
            made: shown,
            from: shown.start,
        }];
    }
    let mut before = 0.0;
    let mut moments = Vec::new();
    for part in parts {
        let (from, until) = (shown.start.max(part.start), shown.stop.min(part.stop));
        let later = before - part.start;
        before += part.seconds();
        if until - from >= SAME {
            moments.push(Moment {
                made: Cut {
                    start: from + later,
                    stop: until + later,
                },
                from,
            });
        }
    }
    moments
}

/// FFmpeg's expression for a time `t` within `moments`.
pub(super) fn enabled(moments: &[Moment]) -> String {
    let mut times: Vec<Cut> = Vec::new();
    for Moment { made, .. } in moments {
        match times.last_mut() {
            Some(last) if made.start - last.stop < SAME => last.stop = made.stop,
            _ => times.push(*made),
        }
    }
    let times: Vec<String> = times
        .iter()
        .map(|Cut { start, stop }| format!("gte(t,{start:.6})*lt(t,{stop:.6})"))
        .collect();
    times.join("+")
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
        let moment = |start, stop, from| Moment {
            made: cut(start, stop),
            from,
        };
        for (parts, times, enable) in [
            (
                vec![],
                vec![moment(2.0, 6.0, 2.0)],
                "gte(t,2.000000)*lt(t,6.000000)",
            ),
            (
                vec![cut(0.0, 3.0), cut(5.0, 9.0)],
                vec![moment(2.0, 3.0, 2.0), moment(3.0, 4.0, 5.0)],
                "gte(t,2.000000)*lt(t,4.000000)",
            ),
            (
                vec![cut(5.0, 7.0), cut(0.0, 3.0)],
                vec![moment(0.0, 1.0, 5.0), moment(4.0, 5.0, 2.0)],
                "gte(t,0.000000)*lt(t,1.000000)+gte(t,4.000000)*lt(t,5.000000)",
            ),
            (vec![cut(6.0, 8.0)], vec![], ""),
        ] {
            let found = moments(shown, &parts);
            assert_eq!(found, times, "{parts:?}");
            assert_eq!(enabled(&found), enable, "{parts:?}");
        }
    }
}
