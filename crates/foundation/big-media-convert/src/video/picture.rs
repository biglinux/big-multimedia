//! The filters a picture goes through and the encoder it ends in.

use big_media_data::i18n::i18n;

use super::parts::Run;
use super::source::{PictureTrack, Range};
use super::{Crop, FrameRate, PictureCodec, PictureEncoding, Quality, Turn, VideoEntry};
use crate::error::{Error, Result};

/// Of the videos that do not say, most by far.
pub(super) const USUAL_RATE: FrameRate = FrameRate {
    frames: 30,
    seconds: 1,
};
/// Light levels HDR10 states for the whole film. In a standard picture they
/// make a player take it for a high one.
const FORGET_LIGHT_LEVELS: &str = "sidedata=mode=delete:type=MASTERING_DISPLAY_METADATA,\
     sidedata=mode=delete:type=CONTENT_LIGHT_LEVEL";

/// Whether a picture in `range` has to become standard for `codec`.
pub(super) fn is_tone_mapped(range: Range, codec: PictureCodec) -> bool {
    range != Range::Standard && !is_deep(codec)
}

/// Whether `codec` is written with more than 256 levels of each color.
pub(super) fn is_deep(codec: PictureCodec) -> bool {
    match codec {
        PictureCodec::H264 | PictureCodec::Vp9 => false,
        PictureCodec::Hevc | PictureCodec::Av1 | PictureCodec::ProRes => true,
    }
}

/// Where a run that only watches the camera move writes how it did, in the
/// folder it runs in.
const MOVES: &str = "moves.trf";

/// The picture as it is encoded this time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Attempt {
    pub(super) encoding: PictureEncoding,
    /// Bits of each second, on average. Two runs reach it; `None` goes by the
    /// quality, in one.
    pub(super) bitrate: Option<f64>,
    /// The first of the two runs was made: for another bitrate, or as the only
    /// one that goes by the quality.
    pub(super) is_counted: bool,
    /// A run that goes by the quality counts for one that has a bitrate.
    pub(super) counts: bool,
    /// Seconds after which a file can begin again, where it matters.
    pub(super) begins_every: Option<f64>,
}

impl Attempt {
    pub(super) fn new(encoding: PictureEncoding) -> Self {
        Self {
            encoding,
            bitrate: None,
            is_counted: false,
            counts: false,
            begins_every: None,
        }
    }

    /// Encode by the quality so that a bitrate may take one run more. Only
    /// these two encoders can.
    pub(super) fn counting(encoding: PictureEncoding) -> Self {
        Self {
            counts: matches!(encoding.codec, PictureCodec::H264 | PictureCodec::Hevc),
            ..Self::new(encoding)
        }
    }

    /// The options of the first or second run, which leave and find what they
    /// count under the name `counts`.
    pub(super) fn run_options(&self, run: u8, counts: &str) -> Vec<String> {
        let run = match self.bitrate {
            Some(_) => run,
            None if self.counts => 1,
            None => return Vec::new(),
        };
        let mut options = vec!["-pass:v:0".to_owned(), run.to_string()];
        if self.counts && self.encoding.codec == PictureCodec::H264 {
            // Else a first run takes no care, since it is thrown away.
            options.extend(["-fastfirstpass:v:0".to_owned(), "0".to_owned()]);
        }
        options.extend(["-passlogfile:v:0".to_owned(), counts.to_owned()]);
        if self.encoding.codec == PictureCodec::Hevc {
            options.extend(["-x265-stats:v:0".to_owned(), format!("{counts}.x265")]);
        }
        options
    }
}

/// The shorter side of the picture `attempt` makes.
pub(super) fn short_side(
    track: &PictureTrack,
    entry: &VideoEntry,
    encoding: &PictureEncoding,
) -> Result<u32> {
    let (width, height) = Shape::new(track, entry, encoding.fit)?.size();
    Ok(width.min(height))
}

/// How one picture is made: FFmpeg's filters and the encoder's options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Drawing {
    /// The filters of a run before, for a picture that has to be steady.
    pub(super) watching: Option<String>,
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
        attempt: &Attempt,
        parts: Option<Run<'_>>,
    ) -> Result<Self> {
        let encoding = &attempt.encoding;
        let shape = Shape::new(track, entry, encoding.fit)?;
        entry.look.check()?;
        let own = track.mean_rate.or(track.marked_rate).unwrap_or(USUAL_RATE);
        let rate = encoding.rate.unwrap_or(own);
        // New frames come last.
        let first = if rate.per_second() < own.per_second() {
            rate
        } else {
            own
        };
        let (watching, filters) = filters(track, entry, encoding, parts, shape, first);
        Ok(Self {
            watching,
            filters,
            encoder: encoder(attempt, shape.size(), rate),
        })
    }
}

/// The filters of the run that only watches, if there is one, and those that
/// make the picture. Fewer frames and fewer pixels come first, so that every
/// filter after them has less to do. `rate` is that of the frames they get.
fn filters(
    track: &PictureTrack,
    entry: &VideoEntry,
    encoding: &PictureEncoding,
    parts: Option<Run<'_>>,
    shape: Shape,
    rate: FrameRate,
) -> (Option<String>, String) {
    let look = &entry.look;
    // The parts of a picture to steady are made one by one: no frame of one
    // reaches the next.
    let has_memory = look.has_memory() && !look.is_steady;
    let mut watching = None;
    let pixels = pixels(encoding);
    let mut filters = Vec::new();
    if track.is_interlaced {
        filters.push("bwdif=mode=send_frame:deint=interlaced".to_owned());
    }
    if has_memory {
        // Else a frame would remember what the cut took out before it.
        filters.extend(look.effects());
    }
    filters.extend(parts.map(|parts| parts.filters(track)));
    let (fewer, more) = encoding
        .rate
        .map_or((None, None), |wanted| rate_filters(track, wanted));
    filters.extend(fewer);
    if !has_memory && !look.effects.is_empty() {
        if look.is_steady {
            watching = Some(watched(&filters));
            filters.push(steadied(rate, pixels));
        }
        filters.extend(look.effects());
    }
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
    let mut size = shape
        .resized
        .map(|(width, height)| format!("w={width}:h={height}"));
    let colors = look.colors(match pixels {
        "yuv420p" => "yuv420p10le",
        "yuva444p10le" => "yuv444p10le",
        deep => deep,
    });
    let is_tone_mapped = is_tone_mapped(range, encoding.codec);
    filters.extend(if range == Range::Standard {
        standard_colors(track)
    } else {
        Some(high_colors(track, range))
    });
    let is_changed = !colors.is_empty() || look.is_steady;
    if !is_tone_mapped || is_changed {
        filters.extend(size.take().map(|size| format!("scale={size}")));
    }
    if range == Range::Standard && track.is_rgb() {
        filters.push("scale=out_color_matrix=bt709:out_range=tv".to_owned());
    }
    let is_watched_small = look.is_steady && watching.is_none();
    if is_watched_small {
        watching = Some(watched(&filters));
    }
    filters.extend(colors);
    if is_tone_mapped {
        let size = size.map_or_else(String::new, |size| size + ":");
        filters.push(format!(
            "zscale={size}t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,\
             tonemap=tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv,\
             {FORGET_LIGHT_LEVELS}"
        ));
    }
    if is_watched_small {
        filters.push(steadied(rate, pixels));
    }
    if shape.resized.is_some() {
        filters.push("setsar=1".to_owned());
    }
    filters.extend(turned(entry.turn, entry.is_mirrored).map(str::to_owned));
    filters.extend(more);
    filters.push(format!("format={pixels}"));
    (watching, filters.join(","))
}

/// The run that writes to [`MOVES`] how what leaves `filters` moves.
fn watched(filters: &[String]) -> String {
    let detect = format!("vidstabdetect=result={MOVES}:shakiness=6");
    [filters, &[detect]].concat().join(",")
}

/// Moves each frame against what [`watched`] wrote, over half a second to each
/// side. That blurs a little, so some of the edges are given back.
fn steadied(rate: FrameRate, pixels: &str) -> String {
    // It takes no more than 8 bits, and would choose by itself.
    let shallow = match pixels {
        "yuv422p10le" => "yuv422p",
        "yuva444p10le" => "yuv444p",
        _ => "yuv420p",
    };
    let smoothing = (rate.per_second() / 2.0).round().max(1.0);
    format!(
        "format={shallow},vidstabtransform=input={MOVES}:smoothing={smoothing},\
         unsharp=5:5:0.8:5:5:0"
    )
}

/// What brings the frames of `track` to `wanted`: a filter for the start that
/// drops some, or one for the end that blends new ones between them.
fn rate_filters(track: &PictureTrack, wanted: FrameRate) -> (Option<String>, Option<String>) {
    let name = format!("{}/{}", wanted.frames, wanted.seconds);
    let drop = Some(format!("fps={name}"));
    let Some(mean) = track.mean_rate.or(track.marked_rate) else {
        return (drop, None);
    };
    let is_steady = track.marked_rate.is_none_or(|marked| !marked.differs(mean));
    if !wanted.differs(mean) {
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
fn encoder(attempt: &Attempt, size: (u32, u32), rate: FrameRate) -> Vec<String> {
    let encoding = &attempt.encoding;
    let begins_again = attempt.begins_every.is_some();
    // For FFmpeg the rate of a picture with uneven frames, as phones record, is
    // that of its shortest one. By it these encoders give each frame too few
    // bits, and mark the file with a level that televisions refuse.
    let FrameRate { frames, seconds } = rate;
    let by_quality = |values: [u8; 6]| values[encoding.quality as usize].to_string();
    let by_speed = |names: [&str; 4]| names[encoding.speed as usize].to_owned();
    let mut options: Vec<(&str, String)> = match encoding.codec {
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
            (
                "-x265-params:v:0",
                // Else pictures after a key frame can need those before it.
                format!(
                    "log-level=error:fps={frames}/{seconds}{}",
                    if begins_again { ":open-gop=0" } else { "" }
                ),
            ),
        ],
        PictureCodec::Av1 => vec![
            ("-c:v:0", "libsvtav1".to_owned()),
            ("-preset:v:0", by_speed(["10", "8", "6", "4"])),
            ("-crf:v:0", by_quality([19, 24, 28, 31, 34, 38])),
            (
                "-svtav1-params:v:0",
                format!(
                    "tune=0:fps-num={frames}:fps-denom={seconds}{}",
                    if begins_again { ":irefresh-type=2" } else { "" }
                ),
            ),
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
    if let Some(bitrate) = attempt.bitrate {
        // VP9 takes both, and then does not pass the quality either.
        options.retain(|(option, _)| match *option {
            "-b:v:0" => false,
            "-crf:v:0" => encoding.codec == PictureCodec::Vp9,
            _ => true,
        });
        options.push(("-b:v:0", format!("{bitrate:.0}")));
    }
    if let Some(seconds) = attempt.begins_every {
        let frames = (seconds * rate.per_second()).round().max(1.0);
        options.push(("-g:v:0", format!("{frames:.0}")));
    }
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
