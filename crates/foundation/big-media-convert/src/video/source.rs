//! The tracks, size, colors and length of a video, read with ffprobe.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use big_media_data::i18n::i18n;
use serde_json::Value;

use super::{Brightness, FrameRate, Turn};
use crate::error::{Error, Result};
use crate::media::{
    AudioTrack, Identity, Media, ffprobe, is_marked, number, report, seconds, text,
};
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
    pub(super) chapters: Vec<Chapter>,
    /// What FFmpeg does not carry over by itself, by the index of the track.
    pub(super) notes: BTreeMap<u32, Notes>,
    pub(super) is_photo: bool,
    /// The time its first second has in the file.
    pub(super) origin: f64,
    pub(super) has_timecode: bool,
    pub(super) has_camera_data: bool,
    /// Where it was recorded, if in the words of Apple's phones alone.
    pub(super) apple_place: Option<String>,
    taken: Option<String>,
}

#[derive(Debug, Clone)]
pub(super) struct PictureTrack {
    pub(super) index: u32,
    pub(super) codec: String,
    /// Width and height as stored, without the borders the file says to cut.
    pub(super) stored: (u32, u32),
    /// The group of streams whose pictures FFmpeg puts together to make it: HEIC
    /// photos come in tiles.
    pub(super) tiles: Option<u32>,
    /// Counterclockwise, in degrees.
    pub(super) rotation: i32,
    /// The file has it mirrored too.
    pub(super) is_mirrored: bool,
    pub(super) pixels: String,
    /// As its codec counts them, ten times the number in H.264.
    level: Option<u32>,
    transfer: String,
    pub(super) primaries: String,
    pub(super) matrix: String,
    /// Its numbers go from 0 to 255 and not from 16 to 235.
    pub(super) is_full: bool,
    /// How many times as wide as high a pixel is once the picture is upright.
    pub(super) pixel_width: f64,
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
    /// The second of the file its first frame is shown at.
    pub(super) begins: f64,
    /// Some frames are stored in another order than they are shown.
    pub(super) is_reordered: bool,
}

/// What a track says of itself besides its tags.
#[derive(Debug, Clone)]
pub(super) struct Notes {
    /// Its marks, such as `default+forced`.
    pub(super) marks: String,
    /// Names of the tags in which Matroska programs count and weigh the encoded
    /// track, wrong for another encoding of it.
    pub(super) measures: Vec<String>,
}

/// Its ends are in seconds of the file.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Chapter {
    pub(super) start: f64,
    pub(super) stop: f64,
    pub(super) title: String,
}

#[derive(Debug, Clone)]
pub(super) struct Cover {
    pub(super) index: u32,
    pub(super) codec: String,
}

/// The subtitles of a video in one language, for a person to choose from.
#[derive(Debug, Clone)]
pub struct SubtitleTrack {
    /// FFmpeg's index of the stream.
    pub stream: u32,
    /// FFmpeg's name of the codec.
    pub codec: String,
    /// The language its tag names, as the file writes it; often empty.
    pub language: String,
    /// It has only what a viewer needs who understands the sound.
    pub is_forced: bool,
}

/// How the brightness of a picture is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Range {
    Standard,
    Pq,
    Hlg,
}

fn rate(stream: &Value, key: &str) -> Option<FrameRate> {
    let (frames, seconds) = text(stream, key).split_once('/')?;
    let (frames, seconds) = (frames.parse().ok()?, seconds.parse().ok()?);
    (frames > 0 && seconds > 0).then_some(FrameRate { frames, seconds })
}

/// The width of a pixel one high, from `shape` as "64:45".
fn pixel_width(shape: &str) -> Option<f64> {
    let (width, height) = shape.split_once(':')?;
    let width = width.parse::<f64>().ok()? / height.parse::<f64>().ok()?;
    (width.is_finite() && width > 0.0).then_some(width)
}

/// Whether the first two rows of `matrix`, as ffprobe writes them, mirror.
fn mirrors(matrix: &str) -> bool {
    let mut rows = matrix.lines().filter_map(|line| {
        let mut row = line.split_once(':')?.1.split_whitespace();
        let mut next = || row.next()?.parse::<f64>().ok();
        Some((next()?, next()?))
    });
    matches!((rows.next(), rows.next()), (Some((a, b)), Some((c, d))) if a * d < b * c)
}

/// How players turn the picture ffprobe describes as `object`: the degrees
/// counterclockwise, as FFmpeg tells them, and whether it is mirrored.
pub(crate) fn marked_turn(object: &Value) -> Option<(i32, bool)> {
    let rotation: f64 = side_data(object).find_map(|data| number(data, "rotation"))?;
    let is_mirrored = side_data(object).any(|data| mirrors(text(data, "displaymatrix")));
    Some((rotation.round() as i32, is_mirrored))
}

/// The options that mark the stream `index` of an input, a copied picture that
/// is `marked` as [`marked_turn`] has it, as turned once more.
pub(crate) fn turn_options(marked: (i32, bool), turn: Turn, index: u32) -> Vec<String> {
    let (rotation, is_mirrored) = marked;
    let told = rotation
        + match turn {
            Turn::None => return Vec::new(),
            Turn::Right => -90,
            Turn::Half => 180,
            Turn::Left => 90,
        };
    // FFmpeg mirrors a picture after it turned it. When it reads the marks of
    // one, it tells the turn as if the mirroring were from top to bottom.
    let written = if is_mirrored { 180 - told } else { told };
    let mut options = vec![
        format!("-display_rotation:{index}"),
        written.rem_euclid(360).to_string(),
    ];
    if is_mirrored {
        options.push(format!("-display_hflip:{index}"));
    }
    options
}

fn side_data(object: &Value) -> impl Iterator<Item = &Value> {
    let list = object.get("side_data_list").and_then(Value::as_array);
    list.into_iter().flatten()
}

/// What is left of a picture of `size` that FFmpeg cuts as `stream` says, to even
/// sides as most pictures need.
fn without_borders(stream: &Value, size: (u32, u32)) -> (u32, u32) {
    let Some(borders) = side_data(stream).find(|data| data.get("crop_top").is_some()) else {
        return size;
    };
    let border = |name| number(borders, name).unwrap_or(0);
    let left = |side: u32, one, other| {
        side.saturating_sub(border(one))
            .saturating_sub(border(other))
    };
    let (width, height) = (
        left(size.0, "crop_left", "crop_right"),
        left(size.1, "crop_top", "crop_bottom"),
    );
    if (width, height) == size {
        size
    } else {
        (width & !1, height & !1)
    }
}

impl Notes {
    fn read(stream: &Value) -> Self {
        const MEASURES: [&str; 4] = ["BPS", "NUMBER_OF_BYTES", "NUMBER_OF_FRAMES", "_STATISTICS"];
        let entries = |name| {
            let object = stream.get(name).and_then(Value::as_object);
            object.into_iter().flatten()
        };
        let marks: Vec<_> = entries("disposition")
            .filter(|(_, mark)| mark.as_i64() == Some(1))
            .map(|(name, _)| name.as_str())
            .collect();
        Self {
            marks: if marks.is_empty() {
                "0".to_owned()
            } else {
                marks.join("+")
            },
            measures: entries("tags")
                .map(|(name, _)| name)
                .filter(|name| MEASURES.iter().any(|measure| name.starts_with(measure)))
                .cloned()
                .collect(),
        }
    }
}

impl Chapter {
    fn read(chapter: &Value, origin: f64) -> Option<Self> {
        Some(Self {
            start: seconds(chapter, "start_time")? - origin,
            stop: seconds(chapter, "end_time")? - origin,
            title: chapter
                .pointer("/tags/title")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        })
    }
}

fn tag<'a>(object: &'a Value, wanted: &str) -> Option<&'a str> {
    let mut tags = object.get("tags")?.as_object()?.iter();
    let (_, value) = tags.find(|(name, _)| name.eq_ignore_ascii_case(wanted))?;
    value.as_str()
}

fn apple_place(report: &Value) -> Option<String> {
    let format = report.get("format")?;
    tag(format, "location")
        .is_none()
        .then(|| tag(format, "com.apple.quicktime.location.ISO6709"))?
        .map(str::to_owned)
}

/// When a video was recorded. A camera that does not know the time writes the
/// first one its clock has.
fn recorded(report: &Value) -> Option<String> {
    let format = report.get("format")?;
    let time =
        tag(format, "com.apple.quicktime.creationdate").or_else(|| tag(format, "creation_time"))?;
    let year: u16 = time.get(..4)?.parse().ok()?;
    (year >= 1990).then(|| time.to_owned())
}

/// When a photo whose first frame is `frame` was taken: `Exif` writes
/// "2024:12:24 20:41:05", with the time zone apart, if at all.
fn photographed(frame: &Value) -> Option<String> {
    let of_exif = |name: &str| {
        let apart = tag(frame, &format!("ExifIFD/{name}"));
        apart.or_else(|| tag(frame, name))
    };
    let time = of_exif("DateTimeOriginal").or_else(|| tag(frame, "DateTime"))?;
    let (day, hour) = time.trim_end_matches(['\0', ' ']).split_once(' ')?;
    // FFmpeg has no name for the tag of the zone.
    let zone = of_exif("0x9011").unwrap_or_default().trim();
    let zone = Some(zone).filter(|zone| zone.starts_with(['+', '-']));
    let day = day.replace(':', "-");
    (day != "0000-00-00").then(|| format!("{day}T{hour}{}", zone.unwrap_or_default()))
}

impl PictureTrack {
    fn read(stream: &Value, origin: f64) -> Option<Self> {
        let stored = without_borders(
            stream,
            (number(stream, "width")?, number(stream, "height")?),
        );
        let (rotation, is_mirrored) = marked_turn(stream).unwrap_or_default();
        let pixel_width = pixel_width(text(stream, "sample_aspect_ratio")).unwrap_or(1.0);
        let dolby_vision = side_data(stream).find(|data| data.get("dv_profile").is_some());
        let other_picture: Option<u32> =
            dolby_vision.and_then(|data| number(data, "dv_bl_signal_compatibility_id"));
        let mean_rate = rate(stream, "avg_frame_rate");
        let marked_rate = rate(stream, "r_frame_rate");
        let is_reordered = number::<u32>(stream, "has_b_frames") > Some(0);
        Some(Self {
            index: number(stream, "index")?,
            codec: text(stream, "codec_name").to_owned(),
            stored: (stored.0 > 0 && stored.1 > 0).then_some(stored)?,
            tiles: None,
            rotation,
            is_mirrored,
            pixels: text(stream, "pix_fmt").to_owned(),
            level: number(stream, "level"),
            transfer: text(stream, "color_transfer").to_owned(),
            primaries: text(stream, "color_primaries").to_owned(),
            matrix: text(stream, "color_space").to_owned(),
            is_full: text(stream, "color_range") == "pc",
            pixel_width: if rotation.rem_euclid(180) == 90 {
                1.0 / pixel_width
            } else {
                pixel_width
            },
            is_interlaced: matches!(text(stream, "field_order"), "tt" | "bb" | "tb" | "bt"),
            // Of a raw tape it is the clock that FFmpeg gives it.
            mean_rate: mean_rate
                .filter(|rate| rate.per_second() <= FrameRate::MOST)
                .or(marked_rate),
            marked_rate,
            is_dolby_vision: dolby_vision.is_some(),
            is_only_dolby_vision: other_picture == Some(0),
            has_scene_brightness: dolby_vision.is_some(),
            has_other_transparency: stream
                .pointer("/tags/alpha_mode")
                .is_some_and(|on| on == "1"),
            begins: seconds(stream, "start_time").map_or(0.0, |begins| begins - origin),
            is_reordered,
        })
    }

    /// The second its first frame is shown at and how long each lasts, unless
    /// they last differently.
    pub(super) fn grid(&self) -> Option<(f64, f64)> {
        let (mean, marked) = (self.mean_rate?, self.marked_rate?);
        (!mean.differs(marked)).then(|| (self.begins, 1.0 / marked.per_second()))
    }

    /// Width and height once turned as the file says.
    pub(super) fn size(&self) -> (u32, u32) {
        let (width, height) = self.stored;
        if self.rotation.rem_euclid(180) == 90 {
            (height, width)
        } else {
            (width, height)
        }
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

    /// Whether FFmpeg has to be told how to bring its colors to BT.709: those
    /// stored in red, green and blue, and those of `ProRes` 4444, which some
    /// programs mark as such.
    pub(super) fn is_rgb(&self) -> bool {
        let pixels = self.pixels.as_str();
        pixels == "pal8"
            || ["gbr", "rgb", "bgr"]
                .iter()
                .any(|kind| pixels.contains(kind))
            || pixels.contains("444p12")
                && matches!(self.matrix.as_str(), "" | "unknown" | "gbr" | "bt709")
    }

    /// Whether it has more than 256 levels of each color.
    pub(super) fn is_deep(&self) -> bool {
        ["p10", "p12", "p14", "p16", "p010", "p016", "p210", "p216"]
            .iter()
            .any(|depth| self.pixels.contains(depth))
    }

    /// Whether what plays H.264 of `level` plays it, if it is H.264.
    pub(super) fn plays_as_h264(&self, level: u32) -> bool {
        matches!(self.pixels.as_str(), "yuv420p" | "yuvj420p")
            && self.level.is_some_and(|own| own <= level)
    }

    /// Whether its pixels are of the kinds every card decodes.
    pub(super) fn is_common(&self) -> bool {
        matches!(self.pixels.as_str(), "yuv420p" | "yuvj420p" | "yuv420p10le")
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
            stream: number(stream, "index")?,
            codec: text(stream, "codec_name").to_owned(),
            language: language.unwrap_or_default().to_owned(),
            is_forced: is_marked(stream, "forced"),
        })
    }

    /// Whether it is text and no picture.
    #[must_use]
    pub fn is_text(&self) -> bool {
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
        let identity = Identity::of(path).map_err(|error| Error::reading(path, error))?;
        let mut source = Self::read(path, identity, &report(path, cancel)?)?;
        if source.has_high_range() && !source.picture.has_scene_brightness {
            source.picture.has_scene_brightness = source.guides_scenes(cancel)?;
        }
        if source.is_photo {
            source.media.duration = None;
            source.picture.name_photo_colors();
            source.read_photo(cancel)?;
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
        // FFmpeg counts the time of everything from here.
        let format = report.pointer("/format").unwrap_or(&Value::Null);
        let origin = seconds(format, "start_time").unwrap_or(0.0);
        let has_length = seconds(format, "duration").is_some();
        let format = text(format, "format_name");
        let mut pictures = streams().filter(is_picture);
        let picture = pictures.find_map(|stream| PictureTrack::read(stream, origin));
        // HEIC and AVIF are of the family of MP4.
        let is_single = |stream: &Value| number(stream, "nb_frames") == Some(1);
        let is_photo = format == "image2"
            || format.ends_with("_pipe")
            || !has_length && streams().filter(is_picture).any(is_single);
        let chapters = report.get("chapters").and_then(Value::as_array);
        let mut source = Self {
            path: path.to_owned(),
            identity,
            picture: picture.ok_or_else(|| {
                Error::new(
                    if streams().any(|stream| text(stream, "codec_type") == "audio") {
                        i18n("This file is only sound. Big Audio Converter converts it.")
                    } else {
                        i18n("This file has no picture to convert.")
                    },
                )
            })?,
            has_other_tracks: streams().filter(is_picture).count() > 1,
            covers: Vec::new(),
            subtitles: Vec::new(),
            attachments: Vec::new(),
            chapters: chapters
                .into_iter()
                .flatten()
                .filter_map(|chapter| Chapter::read(chapter, origin))
                .collect(),
            notes: streams()
                .filter_map(|stream| Some((number(stream, "index")?, Notes::read(stream))))
                .collect(),
            is_photo,
            origin,
            has_timecode: false,
            has_camera_data: false,
            apple_place: apple_place(report),
            taken: recorded(report),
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
                    "text" if !source.chapters.is_empty() => {}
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
        let first = self.first_frame(&[], cancel)?.1;
        Ok(side_data(&first).any(|data| {
            let kind = text(data, "side_data_type");
            kind.starts_with("Dolby Vision") || kind.contains("SMPTE2094-40")
        }))
    }

    /// Read how a photo is turned, which only its frame says, and what its tiles
    /// make together.
    fn read_photo(&mut self, cancel: &Cancel) -> Result<()> {
        let (report, frame) = self.first_frame(&["-show_stream_groups"], cancel)?;
        let groups = report.get("stream_groups").and_then(Value::as_array);
        let is_tiled = |group: &&Value| text(group, "type") == "Tile Grid";
        let is_main = |group: &&Value| group.pointer("/disposition/default") == Some(&1.into());
        let mut tiled = groups.into_iter().flatten().filter(is_tiled);
        let first = tiled.next();
        let group = first.filter(is_main).or(tiled.find(is_main)).or(first);
        let whole = group.and_then(|group| {
            let whole = group.pointer("/components/0")?;
            let size = (number(whole, "width")?, number(whole, "height")?);
            Some((number(group, "index")?, size))
        });
        self.taken = photographed(&frame);
        let picture = &mut self.picture;
        if let Some((index, size)) = whole.filter(|(_, size)| size.0 > 0 && size.1 > 0) {
            (picture.tiles, picture.stored) = (Some(index), size);
        }
        let turn = marked_turn(group.unwrap_or(&frame));
        if let Some(turn) = turn.filter(|_| picture.rotation == 0) {
            (picture.rotation, picture.is_mirrored) = turn;
        }
        Ok(())
    }

    /// What ffprobe says with `options`, and its first frame.
    fn first_frame(&self, options: &[&str], cancel: &Cancel) -> Result<(Value, Value)> {
        let track = self.picture.index.to_string();
        let first = ["-show_frames", "-read_intervals", "%+#1", "-select_streams"];
        let options = [&first[..], &[&track], options].concat();
        let mut report = ffprobe(&self.path, &options, cancel)?;
        let frame = report.pointer_mut("/frames/0").map(Value::take);
        Ok((report, frame.unwrap_or_default()))
    }

    /// The sound tracks.
    #[must_use]
    pub fn sounds(&self) -> Vec<AudioTrack> {
        self.media.tracks()
    }

    /// The one heard where there is place for one, without those `left_out`.
    #[must_use]
    pub fn first_sound(&self, left_out: &BTreeSet<u32>) -> Option<AudioTrack> {
        let mut sounds = self.sounds().into_iter();
        sounds.find(|track| !left_out.contains(&track.stream))
    }

    /// The subtitles.
    #[must_use]
    pub fn subtitles(&self) -> &[SubtitleTrack] {
        &self.subtitles
    }

    /// FFmpeg's name of the codec of the picture.
    #[must_use]
    pub fn codec(&self) -> &str {
        &self.picture.codec
    }

    /// How often the picture changes, on average.
    #[must_use]
    pub fn rate(&self) -> Option<FrameRate> {
        self.picture.mean_rate
    }

    /// The size of its file.
    #[must_use]
    pub fn bytes(&self) -> u64 {
        self.identity.size()
    }

    /// Width and height of the picture as it is shown.
    #[must_use]
    pub fn size(&self) -> (u32, u32) {
        self.picture.size()
    }

    /// How much wider than tall a pixel of [`Self::size`] is shown.
    #[must_use]
    pub fn pixel_aspect(&self) -> f64 {
        self.picture.pixel_width
    }

    /// Whether the file says its picture has high dynamic range.
    #[must_use]
    pub fn has_high_range(&self) -> bool {
        self.picture.range(Brightness::AsWritten) != Range::Standard
    }

    /// Whether it is one picture that lasts as long as wanted.
    #[must_use]
    pub fn is_photo(&self) -> bool {
        self.is_photo
    }

    /// When the camera made it, in ISO 8601 and as the file has it: without a
    /// zone it is the time the clock of the camera showed. `None` when the file
    /// does not say.
    #[must_use]
    pub fn taken(&self) -> Option<&str> {
        self.taken.as_deref()
    }

    /// Its length; `None` when the file does not say.
    #[must_use]
    pub fn seconds(&self) -> Option<f64> {
        self.media.duration
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// As ffprobe tells them of the files of phones.
    #[test]
    fn cameras_tell_time() {
        let video = |tags: Value| recorded(&json!({ "format": { "tags": tags } }));
        let time = "2024-10-11T18:33:15.000000Z";
        assert_eq!(video(json!({ "creation_time": time })).unwrap(), time);
        let apple = "2024-10-11T15:33:15-0300";
        let both = json!({ "creation_time": time, "com.apple.quicktime.creationdate": apple });
        assert_eq!(video(both).unwrap(), apple);
        for unset in ["1904-01-01T00:00:00.000000Z", "\u{e9}\u{e9}\u{e9}", ""] {
            assert_eq!(video(json!({ "creation_time": unset })), None);
        }

        let photo = |tags: Value| photographed(&json!({ "tags": tags }));
        let (changed, original) = ("2025:01:01 00:00:00", "2024:12:24 20:41:05");
        assert_eq!(
            photo(json!({ "DateTime": changed })).unwrap(),
            "2025-01-01T00:00:00"
        );
        let mut tags = json!({ "DateTime": changed, "ExifIFD/DateTimeOriginal": original });
        assert_eq!(photo(tags.clone()).unwrap(), "2024-12-24T20:41:05");
        tags["ExifIFD/0x9011"] = "-03:00".into();
        assert_eq!(photo(tags).unwrap(), "2024-12-24T20:41:05-03:00");
        for unset in ["0000:00:00 00:00:00", "", "2024"] {
            assert_eq!(photo(json!({ "DateTime": unset })), None);
        }
    }
}
