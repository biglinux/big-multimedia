//! The filters a picture goes through and the encoder it ends in.

use big_media_data::i18n::i18n;

use super::source::{PictureTrack, Range};
use super::{Crop, FrameRate, PictureCodec, PictureEncoding, Quality, Turn, VideoEntry};
use crate::error::{Error, Result};

/// Rates closer than this are one: 29.97 and 30.
const SAME_RATE: f64 = 0.005;
/// Of the videos that do not say, most by far.
const USUAL_RATE: FrameRate = FrameRate {
    frames: 30,
    seconds: 1,
};
/// Light levels HDR10 states for the whole film. In a standard picture they
/// make a player take it for a high one.
const FORGET_LIGHT_LEVELS: &str = "sidedata=mode=delete:type=MASTERING_DISPLAY_METADATA,\
     sidedata=mode=delete:type=CONTENT_LIGHT_LEVEL";

/// Whether a picture in `range` has to become standard for `codec`.
pub(super) fn is_tone_mapped(range: Range, codec: PictureCodec) -> bool {
    range != Range::Standard && matches!(codec, PictureCodec::H264 | PictureCodec::Vp9)
}

/// How one picture is made: FFmpeg's filters and the encoder's options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Drawing {
    pub(super) filters: String,
    pub(super) encoder: Vec<String>,
}

/// Where the edges of a picture end up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shape {
    /// Even on both sides, as the encoders need.
    crop: Crop,
    /// The size to bring the crop to, where it is too large.
    resized: Option<(u32, u32)>,
}

impl Shape {
    /// `entry` cropped from `track` and, once turned, within `fit`.
    fn new(track: &PictureTrack, entry: &VideoEntry, fit: Option<(u32, u32)>) -> Result<Self> {
        let (width, height) = track.size();
        let mut crop = entry.crop.unwrap_or(Crop {
            left: 0,
            top: 0,
            width,
            height,
        });
        let is_inside = |start: u32, length: u32, end: u32| {
            length > 1 && start.checked_add(length).is_some_and(|stop| stop <= end)
        };
        if !is_inside(crop.left, crop.width, width) || !is_inside(crop.top, crop.height, height) {
            return Err(Error::new(i18n(
                "The crop does not fit in the picture. Check its numbers.",
            )));
        }
        let pixel = track.pixel();
        let across = f64::from(crop.width) * f64::from(pixel.0) / f64::from(pixel.1);
        let down = f64::from(crop.height);
        let resized = fit.and_then(|(long, short)| {
            let (long, short) = (long.max(short), long.min(short));
            let scale =
                (f64::from(long) / across.max(down)).min(f64::from(short) / across.min(down));
            let even = |side: f64| ((side * scale / 2.0).round() as u32).max(1) * 2;
            (scale < 1.0).then(|| (even(across), even(down)))
        });
        crop.width &= !1;
        crop.height &= !1;
        Ok(Self { crop, resized })
    }

    fn size(self) -> (u32, u32) {
        self.resized.unwrap_or((self.crop.width, self.crop.height))
    }
}

impl Drawing {
    pub(super) fn new(
        track: &PictureTrack,
        entry: &VideoEntry,
        encoding: &PictureEncoding,
    ) -> Result<Self> {
        let shape = Shape::new(track, entry, encoding.fit)?;
        let rate = track.mean_rate.or(track.marked_rate).unwrap_or(USUAL_RATE);
        Ok(Self {
            filters: filters(track, entry, encoding, shape).join(","),
            encoder: encoder(encoding, shape.size(), encoding.rate.unwrap_or(rate)),
        })
    }
}

/// Fewer frames and fewer pixels come first, so that every filter after them
/// has less to do.
fn filters(
    track: &PictureTrack,
    entry: &VideoEntry,
    encoding: &PictureEncoding,
    shape: Shape,
) -> Vec<String> {
    let mut filters = Vec::new();
    if track.is_interlaced {
        filters.push("bwdif=mode=send_frame:deint=interlaced".to_owned());
    }
    let (fewer, more) = encoding
        .rate
        .map_or((None, None), |wanted| rate_filters(track, wanted));
    filters.extend(fewer);
    let Crop {
        left,
        top,
        width,
        height,
    } = shape.crop;
    if (width, height) != track.size() {
        filters.push(format!("crop={width}:{height}:{left}:{top}:exact=1"));
    }

    let range = track.range(entry.brightness);
    let size = shape
        .resized
        .map(|(width, height)| format!("w={width}:h={height}"));
    if range == Range::Standard {
        filters.extend(standard_colors(track));
        filters.extend(size.map(|size| format!("scale={size}")));
        if track.is_rgb() {
            filters.push("scale=out_color_matrix=bt709:out_range=tv".to_owned());
        }
    } else {
        filters.push(high_colors(track, range));
        if is_tone_mapped(range, encoding.codec) {
            let size = size.map_or_else(String::new, |size| size + ":");
            filters.push(format!(
                "zscale={size}t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,\
                 tonemap=tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv,\
                 {FORGET_LIGHT_LEVELS}"
            ));
        } else {
            filters.extend(size.map(|size| format!("scale={size}")));
        }
    }
    if shape.resized.is_some() {
        filters.push("setsar=1".to_owned());
    }
    filters.extend(turned(entry.turn, entry.is_mirrored).map(str::to_owned));
    filters.extend(more);
    filters.push(format!("format={}", pixels(encoding)));
    filters
}

/// What brings the frames of `track` to `wanted`: a filter for the start that
/// drops some, or one for the end that blends new ones between them.
fn rate_filters(track: &PictureTrack, wanted: FrameRate) -> (Option<String>, Option<String>) {
    let name = format!("{}/{}", wanted.frames, wanted.seconds);
    let drop = Some(format!("fps={name}"));
    let Some(mean) = track.mean_rate.or(track.marked_rate) else {
        return (drop, None);
    };
    let differs = |one: FrameRate, other: FrameRate| {
        (one.per_second() / other.per_second() - 1.0).abs() > SAME_RATE
    };
    let is_steady = track
        .marked_rate
        .is_none_or(|marked| !differs(marked, mean));
    if !differs(wanted, mean) {
        (drop.filter(|_| !is_steady), None)
    } else if wanted.per_second() < mean.per_second() {
        (drop, None)
    } else {
        (None, Some(format!("framerate=fps={name}")))
    }
}

/// Names the colors a picture does not name. Players then guess by its size,
/// so a smaller copy would change its colors.
fn standard_colors(track: &PictureTrack) -> Option<String> {
    if track.is_rgb() {
        return None;
    }
    let is_told = |name: &str| !matches!(name, "" | "unknown" | "reserved");
    let (width, height) = track.size();
    let (long, short) = (width.max(height), width.min(height));
    let guess = if long >= 1280 || short > 576 {
        "bt709"
    } else if short == 576 {
        "bt470bg"
    } else {
        "smpte170m"
    };
    let named: Vec<_> = [
        ("colorspace", &track.matrix),
        ("color_primaries", &track.primaries),
    ]
    .into_iter()
    .filter(|(_, told)| !is_told(told))
    .map(|(option, _)| format!("{option}={guess}"))
    .collect();
    (!named.is_empty()).then(|| format!("setparams={}", named.join(":")))
}

/// Names the colors of a picture with a high range, which reach the filters
/// without a name when only the container or the person told them.
fn high_colors(track: &PictureTrack, range: Range) -> String {
    let told = |name: &str, usual: &str| {
        if matches!(name, "" | "unknown" | "reserved") {
            usual.to_owned()
        } else {
            name.to_owned()
        }
    };
    let transfer = if range == Range::Pq {
        "smpte2084"
    } else {
        "arib-std-b67"
    };
    format!(
        "setparams=color_primaries={}:color_trc={transfer}:colorspace={}",
        told(&track.primaries, "bt2020"),
        told(&track.matrix, "bt2020nc"),
    )
}

fn turned(turn: Turn, is_mirrored: bool) -> Option<&'static str> {
    match (turn, is_mirrored) {
        (Turn::None, false) => None,
        (Turn::None, true) => Some("hflip"),
        (Turn::Right, false) => Some("transpose=clock"),
        (Turn::Right, true) => Some("transpose=cclock_flip"),
        (Turn::Half, false) => Some("hflip,vflip"),
        (Turn::Half, true) => Some("vflip"),
        (Turn::Left, false) => Some("transpose=cclock"),
        (Turn::Left, true) => Some("transpose=clock_flip"),
    }
}

fn pixels(encoding: &PictureEncoding) -> &'static str {
    match (encoding.codec, encoding.quality) {
        (PictureCodec::H264 | PictureCodec::Vp9, _) => "yuv420p",
        (PictureCodec::Hevc | PictureCodec::Av1, _) => "yuv420p10le",
        (PictureCodec::ProRes, Quality::Highest) => "yuva444p10le",
        (PictureCodec::ProRes, _) => "yuv422p10le",
    }
}

/// The options that encode pictures of `size` at `rate`.
fn encoder(encoding: &PictureEncoding, size: (u32, u32), rate: FrameRate) -> Vec<String> {
    let by_quality = |values: [u8; 6]| values[encoding.quality as usize].to_string();
    let by_speed = |names: [&str; 4]| names[encoding.speed as usize].to_owned();
    let options: Vec<(&str, String)> = match encoding.codec {
        PictureCodec::H264 => vec![
            ("-c:v:0", "libx264".to_owned()),
            (
                "-preset:v:0",
                by_speed(["faster", "medium", "slow", "veryslow"]),
            ),
            ("-crf:v:0", by_quality([18, 21, 24, 27, 30, 33])),
            ("-profile:v:0", "high".to_owned()),
            ("-level:v:0", h264_level(size, rate).to_owned()),
        ],
        PictureCodec::Hevc => vec![
            ("-c:v:0", "libx265".to_owned()),
            (
                "-preset:v:0",
                by_speed(["faster", "medium", "slow", "slower"]),
            ),
            ("-crf:v:0", by_quality([22, 25, 28, 31, 34, 37])),
            ("-x265-params:v:0", "log-level=error".to_owned()),
        ],
        PictureCodec::Av1 => vec![
            ("-c:v:0", "libsvtav1".to_owned()),
            ("-preset:v:0", by_speed(["10", "8", "6", "4"])),
            ("-crf:v:0", by_quality([19, 24, 28, 31, 34, 38])),
            ("-svtav1-params:v:0", "tune=0".to_owned()),
        ],
        PictureCodec::Vp9 => vec![
            ("-c:v:0", "libvpx-vp9".to_owned()),
            ("-quality:v:0", "good".to_owned()),
            ("-cpu-used:v:0", by_speed(["4", "3", "2", "1"])),
            ("-crf:v:0", by_quality([19, 24, 28, 31, 34, 38])),
            // Else the encoder holds its usual bitrate and not the quality.
            ("-b:v:0", "0".to_owned()),
            ("-row-mt:v:0", "1".to_owned()),
        ],
        PictureCodec::ProRes => vec![
            ("-c:v:0", "prores_ks".to_owned()),
            ("-profile:v:0", by_quality([4, 3, 2, 1, 0, 0])),
            ("-vendor:v:0", "apl0".to_owned()),
        ],
    };
    options
        .into_iter()
        .flat_map(|(option, value)| [option.to_owned(), value])
        .collect()
}

/// The lowest level that takes pictures of `size` at `rate`. Televisions
/// refuse a file marked above what they decode, and x264 keeps to the frames
/// a level lets it look back to only when it is told.
fn h264_level(size: (u32, u32), rate: FrameRate) -> &'static str {
    /// Level, macroblocks in a frame and in a second (ITU-T H.264, table A-1).
    const LEVELS: [(&str, u32, u32); 10] = [
        ("3.1", 3600, 108_000),
        ("3.2", 5120, 216_000),
        ("4.1", 8192, 245_760),
        ("4.2", 8704, 522_240),
        ("5.0", 22_080, 589_824),
        ("5.1", 36_864, 983_040),
        ("5.2", 36_864, 2_073_600),
        ("6.0", 139_264, 4_177_920),
        ("6.1", 139_264, 8_355_840),
        ("6.2", 139_264, 16_711_680),
    ];
    let blocks = f64::from(size.0.div_ceil(16)) * f64::from(size.1.div_ceil(16));
    let each_second = blocks * rate.per_second();
    LEVELS
        .iter()
        .find(|(_, frame, second)| blocks <= f64::from(*frame) && each_second <= f64::from(*second))
        .map_or("6.2", |(level, ..)| level)
}
