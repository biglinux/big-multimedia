//! Joins several videos and photos: each is brought to the same picture size,
//! frame rate and sound.

use std::path::{Path, PathBuf};

use super::parts::Shot;
use super::source::{PictureTrack, VideoSource};
use super::{Fill, Film, FrameRate};
use crate::error::Result;
use crate::media::{Cut, Media, report};
use crate::process::{Cancel, run_in_background};
use crate::render::{Own, Piece, ffmpeg};

/// Seconds a photo is shown that does not say how long.
const PHOTO_LASTS: f64 = 5.0;
/// Part of a clip that may be left out so that no thin border shows around it.
const SLIVER: f64 = 0.02;
/// The blurred copy behind a clip is drawn this many times smaller first.
const BLURRED: u32 = 24;
/// And has this part of its light and colors.
const DARKER: f64 = 0.7;

/// What a shot of a film is brought to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Canvas {
    pub(super) size: (u32, u32),
    pub(super) rate: FrameRate,
    pub(super) fill: Fill,
    /// How many frames it takes.
    pub(super) frames: u64,
}

fn even(side: f64) -> u32 {
    (((side / 2.0).round() * 2.0) as u32).max(2)
}

impl Film {
    /// Whether FFmpeg can make pictures of its size and rate.
    pub(super) fn is_valid(&self) -> bool {
        let (width, height) = self.size;
        let sides = 16..=16_384;
        sides.contains(&width) && sides.contains(&height) && self.rate.is_valid()
    }

    /// The size of its picture, and no larger than `fit` lets it.
    pub(super) fn size_within(&self, fit: Option<(u32, u32)>) -> (u32, u32) {
        let (width, height) = self.size;
        let Some((long, short)) = fit.map(|(one, other)| (one.max(other), one.min(other))) else {
            return (width & !1, height & !1);
        };
        let of = |limit: u32, side: u32| f64::from(limit) / f64::from(side.max(1));
        let share = of(long, width.max(height)).min(of(short, width.min(height)));
        if share >= 1.0 {
            return (width & !1, height & !1);
        }
        let smaller = |side| even(f64::from(side) * share);
        (smaller(width), smaller(height))
    }

    /// What `shot` is brought to, in a picture no larger than `fit` lets it.
    pub(super) fn canvas(&self, fit: Option<(u32, u32)>, shot: Shot<'_>) -> Canvas {
        Canvas {
            size: self.size_within(fit),
            rate: self.rate,
            fill: shot.shown.clip.fill,
            frames: (shot.seconds() * self.rate.per_second()).round() as u64,
        }
    }

    /// `cut` as long as some whole number of its frames.
    fn on_grid(&self, cut: Cut) -> Cut {
        let rate = self.rate.per_second();
        let frames = (cut.seconds() * rate).round().max(1.0);
        Cut {
            stop: cut.start + frames / rate,
            ..cut
        }
    }

    /// What it shows of `source`, of which `parts` are wanted.
    pub(super) fn parts(&self, source: &VideoSource, parts: Vec<Cut>) -> Vec<Cut> {
        let whole = || Cut {
            start: 0.0,
            stop: source.seconds().unwrap_or(PHOTO_LASTS),
        };
        let parts = if parts.is_empty() {
            vec![whole()]
        } else {
            parts
        };
        parts.into_iter().map(|cut| self.on_grid(cut)).collect()
    }
}

impl Canvas {
    /// The part of a picture of `size` to keep and what to bring it to, for a
    /// picture whose pixels are `wide` times as wide as high and whose sides
    /// change places afterwards where `is_turned`.
    pub(super) fn placed(
        &self,
        (width, height): (u32, u32),
        wide: f64,
        is_turned: bool,
    ) -> ((u32, u32), (u32, u32)) {
        let (across, down) = if is_turned {
            (self.size.1, self.size.0)
        } else {
            self.size
        };
        let (shown, high) = (f64::from(width) * wide, f64::from(height));
        let (by_width, by_height) = (f64::from(across) / shown, f64::from(down) / high);
        let (whole, covering) = (by_width.min(by_height), by_width.max(by_height));
        if self.fill == Fill::Covering || covering / whole <= 1.0 + SLIVER {
            let kept = |length: u32, share: f64| (f64::from(length) * share).round() as u32;
            let kept = (
                kept(width, by_width / covering).clamp(2, width),
                kept(height, by_height / covering).clamp(2, height),
            );
            return (kept, (across, down));
        }
        let side = |side: f64, most: u32| even(side * whole).min(most);
        ((width, height), (side(shown, across), side(high, down)))
    }

    /// The filters that place a picture of `size` in the middle of the canvas
    /// and give it all of its frames, which are in the colors of BT.709.
    pub(super) fn filters(&self, size: (u32, u32)) -> Vec<String> {
        let (width, height) = self.size;
        let mut filters = Vec::new();
        if size != self.size {
            let small = |side: u32| (side / BLURRED).max(2);
            // `gblur` writes wrong colors into a picture as small as this.
            let (across, down) = (small(width), small(height));
            let middle = |side: u32, all: u32| (all.saturating_sub(side) / 2) & !1;
            let gray = "(minval+maxval)/2";
            let duller = format!("{gray}+(val-{gray})*{DARKER}");
            filters.push(format!(
                "split[whole][copy];\
                 [copy]scale={across}:{down}:force_original_aspect_ratio=increase:flags=area,\
                 crop={across}:{down},avgblur=2,avgblur=2,\
                 lutyuv=y=minval+(val-minval)*{DARKER}:u={duller}:v={duller},\
                 scale={width}:{height}:flags=bicubic,setsar=1[behind];\
                 [whole]setsar=1[before];\
                 [behind][before]overlay={}:{}:format=auto",
                middle(size.0, width),
                middle(size.1, height),
            ));
        }
        filters.extend([
            "setsar=1".to_owned(),
            // Rounding, or a source that ends early, can miss the last frames.
            self.whole_length(),
            // A player goes by the first clip for all of them.
            "setparams=range=tv:color_primaries=bt709:color_trc=bt709:colorspace=bt709:\
             chroma_location=left"
                .to_owned(),
        ]);
        filters
    }

    /// The filters that give a picture all of its frames, the last one for as
    /// long as others are missing.
    pub(super) fn whole_length(&self) -> String {
        let FrameRate { frames, seconds } = self.rate;
        format!(
            "fps={frames}/{seconds},tpad=stop=-1:stop_mode=clone,trim=end_frame={}",
            self.frames
        )
    }
}

/// The filter that brings a picture of `track` with a standard range, once its
/// numbers go from 16 to 235, to the colors of BT.709, where it has others.
pub(super) fn standard_colors(track: &PictureTrack) -> Option<String> {
    let (matrix, primaries) = track.known_colors();
    if track.is_rgb() || (matrix == "bt709" && primaries == "bt709") {
        return None;
    }
    Some(format!(
        "setparams=colorspace={matrix}:color_primaries={primaries}:color_trc=bt709,\
         zscale=rangein=limited:r=tv:m=709:p=709:t=709:c=left"
    ))
}

/// A sound without anything to hear, for clips that have none.
pub(super) struct Silence {
    path: PathBuf,
    media: Media,
}

impl Silence {
    /// Write it to `folder`.
    pub(super) fn new(folder: &Path, cancel: &Cancel) -> Result<Self> {
        let path = folder.join("silence.wav");
        let mut command = ffmpeg()?;
        command
            .args(["-f", "lavfi", "-i", "anullsrc=r=48000:cl=mono:d=0.1"])
            .arg(&path);
        run_in_background(cancel, vec![command], &|_| {}, |_| Ok(true))?;
        Ok(Self {
            media: Media::read(&report(&path, cancel)?)?,
            path,
        })
    }

    /// As long as `cuts`.
    pub(super) fn piece<'a>(&'a self, cuts: &'a [Cut]) -> Result<Piece<'a>> {
        Ok(Piece {
            path: &self.path,
            media: &self.media,
            stream: self.media.audio(None)?,
            cuts,
            is_filled: true,
            delay: 0.0,
            own: Own::default(),
        })
    }
}
