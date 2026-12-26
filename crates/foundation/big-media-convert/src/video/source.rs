//! What a video holds, track by track.

use std::path::{Path, PathBuf};

use big_media_data::i18n::i18n;
use serde_json::Value;

use super::{Brightness, FrameRate};
use crate::error::{Error, Result};
use crate::media::{AudioTrack, Identity, Media, ffprobe, number, report};
use crate::process::Cancel;

/// A video that was opened and can be converted.
#[derive(Debug, Clone)]
pub struct VideoSource {
    pub(super) path: PathBuf,
    pub(super) identity: Identity,
    pub(super) media: Media,
    pub(super) picture: PictureTrack,
    /// It has a second picture, or a track FFmpeg cannot read.
    pub(super) has_other_tracks: bool,
    pub(super) covers: Vec<Cover>,
    pub(super) subtitles: Vec<SubtitleTrack>,
    /// Indexes of the fonts and other attached files.
    pub(super) attachments: Vec<u32>,
    pub(super) has_timecode: bool,
    pub(super) has_camera_data: bool,
    /// Where it was recorded, if in the words of Apple's phones alone.
    pub(super) apple_place: Option<String>,
}

#[derive(Debug, Clone)]
pub(super) struct PictureTrack {
    pub(super) index: u32,
    pub(super) codec: String,
    /// Width and height as stored.
    stored: (u32, u32),
    /// Width and height of one stored pixel.
    pixel: (u32, u32),
    /// Counterclockwise, in degrees.
    pub(super) rotation: i32,
    pixels: String,
    transfer: String,
    pub(super) primaries: String,
    pub(super) matrix: String,
    pub(super) is_interlaced: bool,
    pub(super) mean_rate: Option<FrameRate>,
    /// The rate every frame would fit, which a varying one does not have.
    pub(super) marked_rate: Option<FrameRate>,
    pub(super) is_dolby_vision: bool,
    /// Its colors are right only through Dolby Vision.
    pub(super) is_only_dolby_vision: bool,
    pub(super) has_scene_brightness: bool,
    /// VP8 and VP9 have it in a picture of its own, which FFmpeg leaves out.
    has_other_transparency: bool,
    pub(super) measures: Vec<String>,
}

#[derive(Debug, Clone)]
pub(super) struct Cover {
    pub(super) index: u32,
    pub(super) codec: String,
}

#[derive(Debug, Clone)]
pub(super) struct SubtitleTrack {
    pub(super) index: u32,
    pub(super) codec: String,
    pub(super) language: String,
    pub(super) is_forced: bool,
}

/// How the brightness of a picture is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Range {
    Standard,
    Pq,
    Hlg,
}

fn text<'a>(object: &'a Value, key: &str) -> &'a str {
    object.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn is_marked(stream: &Value, disposition: &str) -> bool {
    let mark = stream.pointer(&format!("/disposition/{disposition}"));
    mark.and_then(Value::as_i64) == Some(1)
}

/// Two numbers with `between` between them, neither of them 0.
fn pair(text: &str, between: char) -> Option<(u32, u32)> {
    let (one, other) = text.split_once(between)?;
    let pair = (one.parse().ok()?, other.parse().ok()?);
    (pair.0 > 0 && pair.1 > 0).then_some(pair)
}

fn rate(stream: &Value, key: &str) -> Option<FrameRate> {
    let (frames, seconds) = pair(text(stream, key), '/')?;
    Some(FrameRate { frames, seconds })
}

fn side_data(object: &Value) -> impl Iterator<Item = &Value> {
    let list = object.get("side_data_list").and_then(Value::as_array);
    list.into_iter().flatten()
}

/// Names of the tags in which Matroska programs count and weigh an encoded
/// track. They are wrong for another encoding of it.
fn measures(stream: &Value) -> Vec<String> {
    const MEASURES: [&str; 4] = ["BPS", "NUMBER_OF_BYTES", "NUMBER_OF_FRAMES", "_STATISTICS"];
    let tags = stream.get("tags").and_then(Value::as_object);
    let names = tags.into_iter().flat_map(serde_json::Map::keys);
    names
        .filter(|name| MEASURES.iter().any(|measure| name.starts_with(measure)))
        .cloned()
        .collect()
}

fn apple_place(report: &Value) -> Option<String> {
    let tags = report.pointer("/format/tags")?.as_object()?;
    let tag = |wanted: &str| {
        let mut tags = tags.iter();
        tags.find(|(name, _)| name.eq_ignore_ascii_case(wanted))?
            .1
            .as_str()
    };
    tag("location")
        .is_none()
        .then(|| tag("com.apple.quicktime.location.ISO6709"))?
        .map(str::to_owned)
}

impl PictureTrack {
    fn read(stream: &Value) -> Option<Self> {
        let stored = (number(stream, "width")?, number(stream, "height")?);
        let rotation: Option<f64> = side_data(stream).find_map(|data| number(data, "rotation"));
        let dolby_vision = side_data(stream).find(|data| data.get("dv_profile").is_some());
        let other_picture: Option<u32> =
            dolby_vision.and_then(|data| number(data, "dv_bl_signal_compatibility_id"));
        Some(Self {
            index: number(stream, "index")?,
            codec: text(stream, "codec_name").to_owned(),
            stored: (stored.0 > 0 && stored.1 > 0).then_some(stored)?,
            pixel: pair(text(stream, "sample_aspect_ratio"), ':').unwrap_or((1, 1)),
            rotation: rotation.unwrap_or(0.0).round() as i32,
            pixels: text(stream, "pix_fmt").to_owned(),
            transfer: text(stream, "color_transfer").to_owned(),
            primaries: text(stream, "color_primaries").to_owned(),
            matrix: text(stream, "color_space").to_owned(),
            is_interlaced: matches!(text(stream, "field_order"), "tt" | "bb" | "tb" | "bt"),
            mean_rate: rate(stream, "avg_frame_rate"),
            marked_rate: rate(stream, "r_frame_rate"),
            is_dolby_vision: dolby_vision.is_some(),
            is_only_dolby_vision: other_picture == Some(0),
            has_scene_brightness: dolby_vision.is_some(),
            has_other_transparency: stream
                .pointer("/tags/alpha_mode")
                .is_some_and(|on| on == "1"),
            measures: measures(stream),
        })
    }

    /// `one` of the stored width and height, or of a pixel's, as shown.
    fn turned(&self, one: (u32, u32)) -> (u32, u32) {
        if self.rotation.rem_euclid(180) == 90 {
            (one.1, one.0)
        } else {
            one
        }
    }

    /// Width and height once turned as the file says.
    pub(super) fn size(&self) -> (u32, u32) {
        self.turned(self.stored)
    }

    /// Width and height of one pixel, turned as well.
    pub(super) fn pixel(&self) -> (u32, u32) {
        self.turned(self.pixel)
    }

    pub(super) fn range(&self, brightness: Brightness) -> Range {
        match brightness {
            Brightness::Standard => Range::Standard,
            Brightness::Pq => Range::Pq,
            Brightness::Hlg => Range::Hlg,
            Brightness::AsWritten => match self.transfer.as_str() {
                "smpte2084" => Range::Pq,
                "arib-std-b67" => Range::Hlg,
                _ => Range::Standard,
            },
        }
    }

    /// Whether it is stored in red, green and blue.
    pub(super) fn is_rgb(&self) -> bool {
        let pixels = self.pixels.as_str();
        pixels == "pal8"
            || ["gbr", "rgb", "bgr"]
                .iter()
                .any(|kind| pixels.contains(kind))
    }

    pub(super) fn has_transparency(&self) -> bool {
        let pixels = self.pixels.as_str();
        self.has_other_transparency
            || ["yuva", "gbrap", "ya"]
                .iter()
                .any(|kind| pixels.starts_with(kind))
            || ["rgba", "bgra", "argb", "abgr"]
                .iter()
                .any(|kind| pixels.contains(kind))
    }
}

impl SubtitleTrack {
    fn read(stream: &Value) -> Option<Self> {
        let language = stream.pointer("/tags/language").and_then(Value::as_str);
        Some(Self {
            index: number(stream, "index")?,
            codec: text(stream, "codec_name").to_owned(),
            language: language.unwrap_or_default().to_owned(),
            is_forced: is_marked(stream, "forced"),
        })
    }

    /// Whether it is text and no picture.
    pub(super) fn is_text(&self) -> bool {
        self.has_style()
            || matches!(
                self.codec.as_str(),
                "subrip" | "mov_text" | "text" | "webvtt"
            )
    }

    /// Whether its text can have a place, fonts and movement.
    pub(super) fn has_style(&self) -> bool {
        matches!(self.codec.as_str(), "ass" | "ssa")
    }
}

impl VideoSource {
    /// Look into the video at `path`, which is absolute. Blocks while ffprobe
    /// reads it.
    ///
    /// # Errors
    ///
    /// `path` is no regular file, ffprobe cannot read it or is not installed,
    /// it holds no picture, or `cancel` was asked for.
    pub fn open(path: &Path, cancel: &Cancel) -> Result<Self> {
        let identity = Identity::of(path)?;
        let mut source = Self::read(path, identity, &report(path, cancel)?)?;
        if source.has_high_range() && !source.picture.has_scene_brightness {
            source.picture.has_scene_brightness = source.guides_scenes(cancel)?;
        }
        Ok(source)
    }

    /// The video ffprobe wrote `report` on.
    pub(super) fn read(path: &Path, identity: Identity, report: &Value) -> Result<Self> {
        let media = Media::read(report)?;
        let streams = report.get("streams").and_then(Value::as_array);
        let streams = || streams.into_iter().flatten();
        let is_picture = |stream: &&Value| {
            text(stream, "codec_type") == "video" && !is_marked(stream, "attached_pic")
        };
        let picture = streams().filter(is_picture).find_map(PictureTrack::read);
        let mut source = Self {
            path: path.to_owned(),
            identity,
            picture: picture
                .ok_or_else(|| Error::new(i18n("This file has no picture to convert.")))?,
            has_other_tracks: streams().filter(is_picture).count() > 1,
            covers: Vec::new(),
            subtitles: Vec::new(),
            attachments: Vec::new(),
            has_timecode: false,
            has_camera_data: false,
            apple_place: apple_place(report),
            media,
        };
        for stream in streams().filter(|stream| !is_picture(stream)) {
            let Some(index) = number(stream, "index") else {
                continue;
            };
            match text(stream, "codec_type") {
                "video" => source.covers.push(Cover {
                    index,
                    codec: text(stream, "codec_name").to_owned(),
                }),
                "subtitle" => source.subtitles.extend(SubtitleTrack::read(stream)),
                "attachment" => source.attachments.push(index),
                "audio" => source.has_other_tracks |= source.media.audio(Some(index)).is_err(),
                "data" => match text(stream, "codec_tag_string") {
                    "tmcd" => source.has_timecode = true,
                    // The names of the chapters, which FFmpeg reads as chapters.
                    "text" if source.media.chapters > 0 => {}
                    _ => source.has_camera_data = true,
                },
                _ => source.has_other_tracks = true,
            }
        }
        Ok(source)
    }

    /// Whether the first frame tells the brightness of its scene, which
    /// ffprobe says of no track.
    fn guides_scenes(&self, cancel: &Cancel) -> Result<bool> {
        let track = self.picture.index.to_string();
        let first = ["-show_frames", "-read_intervals", "%+#1", "-select_streams"];
        let report = ffprobe(&self.path, &[&first[..], &[&track]].concat(), cancel)?;
        let frames = report.get("frames").and_then(Value::as_array);
        Ok(frames
            .into_iter()
            .flatten()
            .flat_map(side_data)
            .any(|data| {
                let kind = text(data, "side_data_type");
                kind.starts_with("Dolby Vision") || kind.contains("SMPTE2094-40")
            }))
    }

    /// The sound tracks.
    #[must_use]
    pub fn sounds(&self) -> Vec<AudioTrack> {
        self.media.tracks()
    }

    /// Width and height of the picture as it is shown.
    #[must_use]
    pub fn size(&self) -> (u32, u32) {
        self.picture.size()
    }

    /// Whether the file says its picture has high dynamic range.
    #[must_use]
    pub fn has_high_range(&self) -> bool {
        self.picture.range(Brightness::AsWritten) != Range::Standard
    }

    /// Its length; `None` when the file does not say.
    #[must_use]
    pub fn seconds(&self) -> Option<f64> {
        self.media.duration
    }
}
