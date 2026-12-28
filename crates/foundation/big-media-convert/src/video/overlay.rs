//! Pictures and videos laid over a video for a time, such as the words of a title.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::VideoEntry;
use super::picture::own_rate;
use super::source::{Range, VideoSource};
use crate::error::Result;
use crate::filters::invalid;
use crate::media::Cut;
use crate::process::Cancel;

/// How far an overlay may reach, in sides of the picture under it.
const MOST: f64 = 4.0;
/// Times this near are one, rounded differently.
pub(super) const SAME: f64 = 0.002;
/// The longer side of a photo that goes over a video of any size, in pixels.
const LONGEST_PHOTO: u32 = 3840;

/// What an [`Overlay`] shows.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum OverlayKind {
    /// A PNG drawn for its place.
    Drawn,
    /// A photo, upright. It fills its place: what goes over two of the sides is
    /// cut off alike.
    Photo,
    /// A video that plays, in its place as a photo is. Its last picture stays
    /// where it ends before [`Overlay::shown`] does.
    Video {
        /// The second of it that is seen first.
        from: f64,
        /// 0 leaves its sound out, 1 is as it was recorded.
        volume: f64,
    },
}

/// A picture over that of a video. Where it is transparent, the video shows.
/// The original of a video that has one is never removed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Overlay {
    /// Absolute path of the picture.
    #[serde(with = "crate::paths")]
    pub path: PathBuf,
    /// What is in it.
    pub kind: OverlayKind,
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

/// The file of each overlay of a clip, unless it is a drawn one.
pub(super) type Files = Vec<Option<VideoSource>>;

/// Gives the filters that make a picture of this size of a video, for so many
/// seconds from the time 0 on, in the colors of BT.709.
pub(super) type Filling<'a> = &'a dyn Fn(&VideoSource, (u32, u32), f64) -> Result<String>;

/// The picture that overlays go on.
#[derive(Debug, Clone, Copy)]
pub(super) struct Under<'a> {
    pub(super) size: (u32, u32),
    /// FFmpeg's name of its pixels.
    pub(super) pixels: &'static str,
    /// And of the matrix of its colors.
    pub(super) matrix: &'a str,
    /// Its black and its white are those of a film, not those of a photo.
    pub(super) is_limited: bool,
    pub(super) range: Range,
}

impl Under<'_> {
    /// The filters that bring the picture to the pixels and colors told here.
    /// With no name for these, both would meet in the colors of a screen, and
    /// each picture would be converted even to what it is.
    pub(super) fn ready(&self) -> String {
        let Self { pixels, matrix, .. } = self;
        let range = if self.is_limited { ":range=tv" } else { "" };
        format!(
            "setparams=colorspace={matrix}{range},scale=out_color_matrix={matrix},format={pixels}"
        )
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
            && is_side(self.height)
            && match self.kind {
                OverlayKind::Drawn | OverlayKind::Photo => true,
                OverlayKind::Video { from, volume } => {
                    from.is_finite() && from >= 0.0 && (0.0..=2.0).contains(&volume)
                }
            };
        if is_valid { Ok(()) } else { Err(invalid()) }
    }

    /// How loud its sound is, 0 where nothing of it is heard.
    pub(super) fn volume(&self) -> f64 {
        match self.kind {
            OverlayKind::Drawn | OverlayKind::Photo => 0.0,
            OverlayKind::Video { volume, .. } => volume,
        }
    }

    /// When a picture made of `parts` of the clip, or of all of it, shows
    /// `video`, which is this one, and from which of its seconds on.
    pub(super) fn played(&self, video: &VideoSource, parts: &[Cut]) -> Vec<Moment> {
        let OverlayKind::Video { from, .. } = self.kind else {
            return Vec::new();
        };
        let end = video.seconds().unwrap_or(f64::INFINITY);
        moments(self.shown, parts)
            .into_iter()
            .map(|moment| Moment {
                from: moment.from - self.shown.start + from,
                ..moment
            })
            .filter(|moment| moment.from + SAME < end)
            .collect()
    }

    /// Put it into `folder`, where FFmpeg runs and [`laid`] finds it: there no
    /// letter of its path can mean something in a filter. `file` is what it
    /// shows, unless that is drawn.
    fn place(
        &self,
        file: Option<&VideoSource>,
        number: usize,
        folder: &Path,
        cancel: &Cancel,
    ) -> Result<()> {
        let to = folder.join(name(number));
        match file {
            None => std::fs::copy(&self.path, to).map(drop)?,
            Some(video) if !video.is_photo() => {
                // A picture of several tries is made in one folder.
                match std::os::unix::fs::symlink(&video.path, to) {
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    placed => placed?,
                }
            }
            Some(photo) => {
                let (width, height) = photo.size();
                let longest = width.max(height).min(LONGEST_PHOTO);
                let longest = u16::try_from(longest).unwrap_or(u16::MAX);
                std::fs::write(to, photo.still(longest, &[], cancel)?)?;
            }
        }
        Ok(())
    }

    /// Its corner and its size on what is under it, in pixels.
    fn bounds(&self, under: &Under<'_>) -> [f64; 4] {
        let (width, height) = (f64::from(under.size.0), f64::from(under.size.1));
        let side = |share: f64, of: f64| (share * of).round().max(1.0);
        [
            (self.left * width).round(),
            (self.top * height).round(),
            side(self.width, width),
            side(self.height, height),
        ]
    }

    /// The filters that make `[over]` of the picture placed as `number`.
    fn picture(&self, number: usize, under: &Under<'_>) -> String {
        let [_, _, across, down] = self.bounds(under);
        let level = level(under.range).unwrap_or_default();
        let (whole, cut) = if self.kind == OverlayKind::Photo {
            (
                ":force_original_aspect_ratio=increase",
                format!(",crop={across}:{down}"),
            )
        } else {
            ("", String::new())
        };
        format!(
            "movie={},{level}scale={across}:{down}{whole}:flags=lanczos:out_color_matrix={}{cut},\
             format={}",
            name(number),
            under.matrix,
            under.together().0
        )
    }

    /// The filters that make `[over]` of `video`, placed as `number`, during
    /// `moment`.
    fn video(
        &self,
        video: &VideoSource,
        number: usize,
        under: &Under<'_>,
        moment: Moment,
        filling: Filling<'_>,
    ) -> Result<String> {
        let Moment { made, from } = moment;
        let [_, _, across, down] = self.bounds(under);
        let track = &video.picture;
        let first = video.origin + from;
        // The picture in sight then began before.
        let before = first - 1.0 / own_rate(track).per_second();
        let until = first + made.seconds();
        let seek = if from > 0.0 {
            format!(":seek_point={from:.6}")
        } else {
            String::new()
        };
        let filled = filling(video, (across as u32, down as u32), made.seconds())?;
        let level = level(under.range);
        let level = level.map_or_else(String::new, |level| format!("format=gbrp,{level}"));
        Ok(format!(
            "movie={}:stream_index={}{seek},trim=start={before:.6}:end={until:.6},\
             setpts=PTS-{first:.6}/TB,{filled},setpts=PTS+{:.6}/TB,{level}\
             scale=out_color_matrix={},format={},tpad=stop=-1:stop_mode=clone",
            name(number),
            track.index,
            made.start,
            under.matrix,
            under.together().0
        ))
    }
}

/// White as bright as paper in the light around, not as the sun.
fn level(range: Range) -> Option<String> {
    let level = match range {
        Range::Standard => return None,
        Range::Pq => 0.58,
        Range::Hlg => 0.75,
    };
    Some(format!(
        "colorchannelmixer=rr={level}:gg={level}:bb={level},"
    ))
}

fn name(number: usize) -> String {
    format!("over-{number}.png")
}

/// The files that the overlays of each clip of `entry` show, unless they are
/// drawn ones.
pub(super) fn open(entry: &VideoEntry, cancel: &Cancel) -> Result<Vec<Files>> {
    let clips = entry.clips().map(|clip| {
        let files = clip.overlays.iter().map(|overlay| {
            overlay.check()?;
            match overlay.kind {
                OverlayKind::Drawn => Ok(None),
                OverlayKind::Photo | OverlayKind::Video { .. } => {
                    VideoSource::open(&overlay.path, cancel).map(Some)
                }
            }
        });
        files.collect()
    });
    clips.collect()
}

/// Put `overlays`, which show `files`, where [`laid`] finds them in `folder`.
pub(super) fn place(
    overlays: &[Overlay],
    files: &[Option<VideoSource>],
    folder: &Path,
    cancel: &Cancel,
) -> Result<()> {
    let files = files
        .iter()
        .map(Option::as_ref)
        .chain(std::iter::repeat(None));
    let mut numbered = overlays.iter().zip(files).enumerate();
    numbered.try_for_each(|(number, (overlay, file))| overlay.place(file, number, folder, cancel))
}

/// The filters that lay `overlays`, which show `files`, in order on a picture
/// that shows `parts` of its clip, or all of it. `None` where it shows no moment
/// that has any.
pub(super) fn laid(
    overlays: &[Overlay],
    files: &[Option<VideoSource>],
    under: &Under<'_>,
    parts: &[Cut],
    filling: Filling<'_>,
) -> Result<Option<String>> {
    let mut layers = Vec::new();
    for (number, overlay) in overlays.iter().enumerate() {
        let video = files.get(number).and_then(Option::as_ref);
        if let Some(video) = video.filter(|_| matches!(overlay.kind, OverlayKind::Video { .. })) {
            for moment in overlay.played(video, parts) {
                let over = overlay.video(video, number, under, moment, filling)?;
                layers.push((overlay, over, enabled(&[moment])));
            }
        } else {
            let moments = moments(overlay.shown, parts);
            if !moments.is_empty() {
                layers.push((overlay, overlay.picture(number, under), enabled(&moments)));
            }
        }
    }
    if layers.is_empty() {
        return Ok(None);
    }
    let mut filters = under.ready();
    for (number, (overlay, over, enabled)) in layers.into_iter().enumerate() {
        let [left, top, ..] = overlay.bounds(under);
        // A video that went on after the picture under it would make it longer.
        let ends = match overlay.kind {
            OverlayKind::Drawn | OverlayKind::Photo => "",
            OverlayKind::Video { .. } => ":shortest=1",
        };
        filters += &format!(
            "[under{number}];{over}[over{number}];[under{number}][over{number}]\
             overlay={left}:{top}:format={}{ends}:enable='{enabled}'",
            under.together().1,
        );
    }
    Ok(Some(filters))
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
