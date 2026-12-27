//! A new video made of several videos and photos.

use std::borrow::Borrow;
use std::path::PathBuf;

use big_media_convert::{Clip, Fill, Film, FrameRate, VideoEntry, VideoSource};
use serde::{Deserialize, Serialize};

use crate::edits::Edits;
use crate::unfinished::path_as_text;

/// The shorter side a photo asks for at most: its own is far more than a video
/// needs.
const MOST_FOR_A_PHOTO: u32 = 1080;
/// The shorter side of 4K.
const MOST: u32 = 2160;
/// Frames in a second where there are only photos.
const OF_PHOTOS: f64 = 30.0;
/// And the most there are.
const MOST_FRAMES: f64 = 60.0;

/// The shape of the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Shape {
    /// 16:9, for televisions and computers.
    Wide,
    /// 9:16, for a phone held upright.
    Tall,
    /// 1:1.
    Square,
}

/// What a new video shows with the clip it begins with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Joined {
    pub shape: Shape,
    /// How the first clip is brought to it.
    pub fill: Fill,
    /// The clips after the first.
    pub then: Vec<JoinedClip>,
}

/// A clip after the first one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JoinedClip {
    /// Absolute path.
    #[serde(with = "path_as_text")]
    pub path: PathBuf,
    /// Its `cuts` say how long a photo is shown.
    pub edits: Edits,
    pub fill: Fill,
}

impl Shape {
    /// The one nearest to that of a picture of `size`.
    #[must_use]
    pub fn of((width, height): (u32, u32)) -> Self {
        match (width * 4 > height * 5, height * 4 > width * 5) {
            (true, _) => Self::Wide,
            (_, true) => Self::Tall,
            _ => Self::Square,
        }
    }

    /// Width and height with a shorter side of `short`.
    #[must_use]
    pub fn size(self, short: u32) -> (u32, u32) {
        let long = (short * 16 / 9).next_multiple_of(2);
        match self {
            Self::Wide => (long, short),
            Self::Tall => (short, long),
            Self::Square => (short, short),
        }
    }

    /// The shorter side with which it has all the detail of a picture of `size`.
    fn short_for(self, (width, height): (u32, u32)) -> u32 {
        let (long, short) = (width.max(height), width.min(height));
        match self {
            Self::Wide | Self::Tall => short.max((long * 9).div_ceil(16)),
            Self::Square => short,
        }
    }
}

impl Joined {
    /// Whether the first clip fills the screen, a wide one.
    pub(crate) fn is_covering(&self) -> bool {
        self.shape == Shape::Wide && self.fill == Fill::Covering
    }

    /// Make `video`, whose clip has the changes of `first`, the whole of it.
    /// `sources` are the files of its clips, in order.
    pub(crate) fn apply(
        &self,
        video: &mut VideoEntry,
        first: &Edits,
        sources: &[impl Borrow<VideoSource>],
    ) {
        let then = self.then.iter().map(|then| {
            let mut clip = Clip::new(then.path.clone());
            then.edits.apply(&mut clip);
            clip.fill = then.fill;
            clip
        });
        video.clip.fill = self.fill;
        let mut film = Film {
            then: then.collect(),
            size: self.size(first, sources),
            rate: rate(sources),
        };
        let edits: Vec<_> = self.edits(first).collect();
        if edits.iter().any(|edits| edits.equalizer.is_some()) {
            // One of its own is in the place of that for the whole video.
            let whole = &mut video.output.effects.equalizer;
            let clips = std::iter::once(&mut video.clip).chain(&mut film.then);
            for (clip, edits) in clips.zip(edits) {
                clip.equalizer = edits.equalizer.unwrap_or(*whole);
            }
            whole.fill(0.0);
        }
        video.film = Some(film);
    }

    /// What is changed in each clip, in order.
    fn edits<'a>(&'a self, first: &'a Edits) -> impl Iterator<Item = &'a Edits> {
        std::iter::once(first).chain(self.then.iter().map(|then| &then.edits))
    }

    /// Width and height that keep the detail of every video in it.
    pub fn size(&self, first: &Edits, sources: &[impl Borrow<VideoSource>]) -> (u32, u32) {
        let short = self.edits(first).zip(sources).map(|(edits, source)| {
            let source = source.borrow();
            let whole = source.size();
            let seen = edits.crop.map_or(whole, |crop| (crop.width, crop.height));
            let short = self.shape.short_for(seen);
            if source.is_photo() {
                short.min(MOST_FOR_A_PHOTO)
            } else {
                short
            }
        });
        let short = short.max().unwrap_or(MOST_FOR_A_PHOTO).clamp(16, MOST);
        self.shape.size(short.next_multiple_of(2))
    }
}

/// The highest rate of the videos among `sources`.
fn rate(sources: &[impl Borrow<VideoSource>]) -> FrameRate {
    let rates = sources.iter().filter_map(|source| {
        let source = source.borrow();
        let rate = source.rate().filter(|_| !source.is_photo())?;
        Some(rate.per_second())
    });
    let highest = rates.max_by(f64::total_cmp).unwrap_or(OF_PHOTOS);
    usual(highest.min(MOST_FRAMES))
}

/// `rate`, or the one cameras aim at where it is near: that of a phone wavers.
fn usual(rate: f64) -> FrameRate {
    let usual = [23.976, 24.0, 25.0, 29.97, 30.0, 48.0, 50.0, 59.94, 60.0];
    let near = usual.into_iter().min_by(|one, other| {
        let distance = |usual: &f64| (usual - rate).abs();
        distance(one).total_cmp(&distance(other))
    });
    let near = near.filter(|near| (near / rate - 1.0).abs() < 0.02);
    let rate = FrameRate::from_decimal(near.unwrap_or(rate));
    rate.unwrap_or(FrameRate {
        frames: OF_PHOTOS as u32,
        seconds: 1,
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::Command;

    use big_media_convert::{Cancel, Crop, Cut};

    use super::*;
    use crate::choices::Choices;

    fn made(path: &Path, size: &str, rate: &str, frames: &str) -> VideoSource {
        let picture = format!("testsrc2=size={size}:rate={rate}");
        let status = Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-f", "lavfi", "-i", &picture])
            .args(["-frames:v", frames, "-pix_fmt", "yuvj420p"])
            .arg(path)
            .status();
        assert!(status.expect("ffmpeg").success());
        VideoSource::open(path, &Cancel::default()).expect("a source")
    }

    #[test]
    fn a_shape_keeps_the_detail_of_a_picture() {
        let cases = [
            (Shape::Wide, (1920, 1080), (1920, 1080)),
            (Shape::Wide, (1920, 800), (1920, 1080)),
            (Shape::Wide, (1080, 1920), (1920, 1080)),
            (Shape::Wide, (640, 480), (854, 480)),
            (Shape::Tall, (1080, 1920), (1080, 1920)),
            (Shape::Tall, (1280, 720), (720, 1280)),
            (Shape::Square, (1920, 1080), (1080, 1080)),
        ];
        for (shape, picture, film) in cases {
            let size = shape.size(shape.short_for(picture));
            assert_eq!(size, film, "{shape:?} of {picture:?}");
        }
    }

    #[test]
    fn a_shape_is_that_of_the_first_picture() {
        let of = |width, height| Shape::of((width, height));
        assert_eq!([of(1920, 1080), of(640, 480)], [Shape::Wide; 2]);
        assert_eq!([of(1080, 1920), of(3024, 4032)], [Shape::Tall; 2]);
        assert_eq!([of(1000, 1000), of(1080, 1000)], [Shape::Square; 2]);
    }

    #[test]
    fn a_wavering_rate_becomes_the_usual_one() {
        let usual = |rate| {
            let FrameRate { frames, seconds } = usual(rate);
            (frames, seconds)
        };
        assert_eq!(usual(29.87), (30_000, 1001));
        assert_eq!(usual(30.01), (30, 1));
        assert_eq!(usual(59.7), (60_000, 1001));
        assert_eq!(usual(23.98), (24_000, 1001));
        assert_eq!(usual(15.0), (15, 1));
        assert_eq!(usual(0.5), (30, 1));
    }

    #[test]
    fn clips_become_one_video() {
        let folder = tempfile::tempdir().expect("a folder");
        let place = |name: &str| folder.path().join(name);
        let (video, photo) = (place("beach.mp4"), place("cake.jpg"));
        let sources = [
            made(&video, "320x180", "25", "10"),
            made(&photo, "3000x2000", "1", "1"),
        ];
        let cropped = Edits {
            crop: Some(Crop {
                left: 0,
                top: 0,
                width: 160,
                height: 90,
            }),
            ..Edits::NONE
        };
        let shown = Edits {
            cuts: vec![Cut {
                start: 0.0,
                stop: 3.0,
            }],
            equalizer: Some([3.0; 10]),
            volume: 0.5,
            ..Edits::NONE
        };
        let joined = Joined {
            shape: Shape::Wide,
            fill: Fill::Covering,
            then: vec![JoinedClip {
                path: photo.clone(),
                edits: shown.clone(),
                fill: Fill::Whole,
            }],
        };
        let mut output = Choices::default().output(false);
        output.effects.equalizer = [-2.0; 10];
        let mut entry = VideoEntry::new(video, output);
        joined.apply(&mut entry, &cropped, &sources);
        assert_eq!(entry.clip.fill, Fill::Covering);
        // Each has one, so that of the whole video has nothing left to do.
        assert_eq!(entry.output.effects.equalizer, [0.0; 10]);
        assert_eq!(entry.clip.equalizer, [-2.0; 10]);
        let film = entry.film.expect("a film");
        assert_eq!((film.size, film.rate.per_second()), ((1920, 1080), 25.0));
        assert_eq!(film.then[0].equalizer, [3.0; 10]);
        assert_eq!((entry.clip.volume, film.then[0].volume), (1.0, 0.5));
        assert_eq!(
            (&film.then[0].path, &film.then[0].cuts),
            (&photo, &shown.cuts)
        );

        // Without the photo only the part that is seen counts.
        let alone = Joined {
            then: Vec::new(),
            ..joined
        };
        assert_eq!(alone.size(&cropped, &sources[..1]), (160, 90));
        assert_eq!(rate(&sources[1..]).per_second(), OF_PHOTOS);
    }
}
