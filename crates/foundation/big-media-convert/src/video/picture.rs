//! The filters a picture goes through and the encoder it ends in.

use std::path::PathBuf;

use big_media_data::i18n::i18n;

use super::card::Card;
use super::cover::{Area, Cover, come_and_go, hidden};
use super::film::{Canvas, standard_colors};
use super::overlay::{Under, laid};
use super::parts::{Run, Shot, Shown};
use super::source::{PictureTrack, Range, VideoSource};
use super::{
    Clip, Crop, Fill, FrameRate, Look, PictureCodec, PictureEncoding, Quality, Turn, VideoEntry,
    VideoOutput,
};
use crate::error::{Error, Result};
use crate::media::Cut;

/// Of the videos that do not say, most by far.
pub(super) const USUAL_RATE: FrameRate = FrameRate {
    frames: 30,
    seconds: 1,
};
/// Light levels HDR10 states for the whole film. In a standard picture they
/// make a player take it for a high one.
const FORGET_LIGHT_LEVELS: &str = "sidedata=mode=delete:type=MASTERING_DISPLAY_METADATA,\
     sidedata=mode=delete:type=CONTENT_LIGHT_LEVEL";

/// Whether a picture in `range` has to become standard for `codec`, or for a
/// film, whose clips have to match.
pub(super) fn is_tone_mapped(range: Range, codec: PictureCodec, is_film: bool) -> bool {
    range != Range::Standard && (is_film || !can_be_deep(codec))
}

/// Whether `codec` is ever written with more than 256 levels of each color.
pub(super) fn can_be_deep(codec: PictureCodec) -> bool {
    match codec {
        PictureCodec::H264 | PictureCodec::Vp9 => false,
        PictureCodec::Hevc | PictureCodec::Av1 | PictureCodec::ProRes => true,
    }
}

/// Whether a picture is written as `codec` with more than 256 levels of each
/// color. In H.265 they take a third more of the processor, for no closer a
/// picture unless its source `is_deep` too.
pub(super) fn becomes_deep(is_deep: bool, codec: PictureCodec) -> bool {
    can_be_deep(codec) && (codec != PictureCodec::Hevc || is_deep)
}

/// Bits of a second below which encoders take a number for thousands of them.
const LEAST_BITRATE: f64 = 2000.0;

/// Where a run that only watches the camera move writes how it did, in the
/// folder it runs in.
const MOVES: &str = "moves.trf";
/// The start of the names of what a run counts there for the next.
const COUNTS: &str = "counts";

/// Bits of each second of a picture, or of one part of it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Bitrate {
    mean: f64,
    /// The mean of all of the picture, unless this part has more.
    of_all: f64,
}

impl Bitrate {
    pub(super) fn new(mean: f64) -> Self {
        Self { mean, of_all: mean }
    }

    /// For a part that needs `times` the mean. A photo has nearly all of its
    /// bits in the first frame, so what a moment may take does not shrink too.
    pub(super) fn part(self, times: f64) -> Self {
        let mean = (self.mean * times).max(LEAST_BITRATE);
        Self {
            mean,
            of_all: self.of_all.max(mean),
        }
    }

    pub(super) fn mean(self) -> f64 {
        self.mean.round()
    }

    /// What a busy scene may take, or it can need more at once than a television
    /// reads.
    pub(super) fn most(self) -> f64 {
        (self.of_all.round() * 1.5).floor()
    }

    /// The bits read before they are shown.
    pub(super) fn buffer(self) -> f64 {
        self.of_all.round() * 2.0
    }
}

/// What a run that goes by the quality leaves for one that has a bitrate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Counts {
    Nothing,
    /// Its counts. Its picture is thrown away.
    Alone,
    /// Its counts, and a picture that may be small enough by itself.
    Kept,
}

/// The picture as it is encoded this time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Attempt<'a> {
    pub(super) encoding: PictureEncoding,
    /// `None` is the processor.
    pub(super) card: Option<&'a Card>,
    /// Two runs reach it; `None` goes by the quality, in one.
    pub(super) bitrate: Option<Bitrate>,
    /// The first of the two runs was made: for another bitrate, or as the only
    /// one that goes by the quality.
    pub(super) is_counted: bool,
    /// What a run that goes by the quality counts for one that has a bitrate.
    pub(super) counts: Counts,
    /// Seconds after which a file can begin again, where it matters.
    pub(super) begins_every: Option<f64>,
}

impl<'a> Attempt<'a> {
    pub(super) fn new(encoding: PictureEncoding, card: Option<&'a Card>) -> Self {
        Self {
            encoding,
            card,
            bitrate: None,
            is_counted: false,
            counts: Counts::Nothing,
            begins_every: None,
        }
    }

    /// Encode by the quality so that a bitrate may take one run more. Only two
    /// encoders can, both in the processor.
    pub(super) fn counting(self) -> Self {
        let codec = self.encoding.codec;
        let can = self.card.is_none() && matches!(codec, PictureCodec::H264 | PictureCodec::Hevc);
        Self {
            counts: if can { Counts::Kept } else { Counts::Nothing },
            ..self
        }
    }

    /// The run that counts for several parts before any is encoded, by the
    /// quality, so that its sizes tell what each of them needs. `None` where it
    /// was made or no encoder can.
    pub(super) fn sharing(self) -> Option<Self> {
        let can = self.needs_counting() && self.counting().counts == Counts::Kept;
        can.then_some(Self {
            bitrate: None,
            counts: Counts::Alone,
            ..self
        })
    }

    /// For a part that needs `times` as many bits each second as all of them.
    pub(super) fn for_part(self, times: f64) -> Self {
        let bitrate = self.bitrate.map(|bitrate| bitrate.part(times));
        Self { bitrate, ..self }
    }

    /// Whether a run has to count first. A card does so while it encodes.
    pub(super) fn needs_counting(&self) -> bool {
        self.bitrate.is_some() && !self.is_counted && self.card.is_none()
    }

    /// The options of the first or second run, which leave and find what they
    /// count in the folder they run in.
    pub(super) fn run_options(&self, run: u8) -> Vec<String> {
        let run = match self.bitrate {
            _ if self.card.is_some() => return Vec::new(),
            Some(_) => run,
            None if self.counts == Counts::Nothing => return Vec::new(),
            None => 1,
        };
        let mut options = vec!["-pass:v:0".to_owned(), run.to_string()];
        if self.counts == Counts::Kept && self.encoding.codec == PictureCodec::H264 {
            // Else a first run takes no care, since it is thrown away.
            options.extend(["-fastfirstpass:v:0".to_owned(), "0".to_owned()]);
        }
        options.extend(["-passlogfile:v:0".to_owned(), COUNTS.to_owned()]);
        if self.encoding.codec == PictureCodec::Hevc {
            options.extend(["-x265-stats:v:0".to_owned(), format!("{COUNTS}.x265")]);
        }
        options
    }
}

pub(super) fn own_rate(track: &PictureTrack) -> FrameRate {
    track.mean_rate.or(track.marked_rate).unwrap_or(USUAL_RATE)
}

/// The size of the picture `encoding` makes, before any turn.
pub(super) fn new_size(
    track: &PictureTrack,
    entry: &VideoEntry,
    encoding: &PictureEncoding,
) -> Result<(u32, u32)> {
    if let Some(film) = &entry.film {
        return Ok(film.size_within(encoding.fit));
    }
    Ok(Shape::new(track, &entry.clip, encoding.fit)?.size())
}

/// Its shorter side.
pub(super) fn short_side(
    track: &PictureTrack,
    entry: &VideoEntry,
    encoding: &PictureEncoding,
) -> Result<u32> {
    let (width, height) = new_size(track, entry, encoding)?;
    Ok(width.min(height))
}

/// How one picture is made: FFmpeg's filters and the encoder's options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Drawing<'a> {
    /// `None` is the processor.
    pub(super) card: Option<&'a Card>,
    /// No filter needs the frames outside the card.
    stays: bool,
    /// The track that the filters turn as its file says, in place of FFmpeg, which
    /// does it outside the card.
    turns_upright: Option<u32>,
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
    /// `clip` cropped from `track` and, once turned, within `fit`.
    fn new(track: &PictureTrack, clip: &Clip, fit: Option<(u32, u32)>) -> Result<Self> {
        let crop = Self::crop(track, clip)?;
        let resized = fit.and_then(|(long, short)| {
            let (long, short) = (long.max(short), long.min(short));
            let (width, height) = if crop.width < crop.height {
                (short, long)
            } else {
                (long, short)
            };
            // The side that `limit` leaves to `side` in a picture of the same shape.
            let beside = |limit: u32, side: u32, other: u32| {
                let length = u64::from(limit) * u64::from(side) / u64::from(other);
                u32::try_from(length).unwrap_or(u32::MAX)
            };
            let even = |side: u32| (side & !1).max(2);
            let is_larger = crop.width > width || crop.height > height;
            is_larger.then(|| {
                (
                    even(width.min(beside(height, crop.width, crop.height))),
                    even(height.min(beside(width, crop.height, crop.width))),
                )
            })
        });
        Ok(Self { crop, resized })
    }

    /// `clip` cropped from `track` and brought to `canvas`.
    fn on(canvas: &Canvas, track: &PictureTrack, clip: &Clip) -> Result<Self> {
        let whole = Self::crop(track, clip)?;
        let is_turned = matches!(clip.turn, Turn::Right | Turn::Left);
        let size = (whole.width, whole.height);
        let ((width, height), size) = canvas.placed(size, track.pixel_width, is_turned);
        let crop = Crop {
            left: whole.left + (whole.width - width) / 2,
            top: whole.top + (whole.height - height) / 2,
            width,
            height,
        };
        Ok(Self {
            crop,
            resized: (size != (width, height)).then_some(size),
        })
    }

    fn crop(track: &PictureTrack, clip: &Clip) -> Result<Crop> {
        let (width, height) = track.size();
        let mut crop = clip.crop.unwrap_or(Crop {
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
        crop.width &= !1;
        crop.height &= !1;
        Ok(crop)
    }

    fn size(self) -> (u32, u32) {
        self.resized.unwrap_or((self.crop.width, self.crop.height))
    }

    /// Whether the picture has more pixels in the end than in its source.
    fn is_enlarged(self) -> bool {
        let (width, height) = self.size();
        width * height > self.crop.width * self.crop.height
    }

    /// The size of the picture after `turn`.
    fn shown(self, turn: Turn) -> (u32, u32) {
        let (width, height) = self.size();
        match turn {
            Turn::None | Turn::Half => (width, height),
            Turn::Right | Turn::Left => (height, width),
        }
    }
}

impl<'a> Drawing<'a> {
    pub(super) fn new(
        shot: Shot<'_>,
        output: &VideoOutput,
        attempt: &Attempt<'a>,
        canvas: Option<&Canvas>,
    ) -> Result<Self> {
        let Shown {
            clip, source, over, ..
        } = shot.shown;
        let track = &source.picture;
        let encoding = &attempt.encoding;
        let shape = match canvas {
            Some(canvas) => Shape::on(canvas, track, clip)?,
            None => Shape::new(track, clip, encoding.fit)?,
        };
        clip.look.check()?;
        clip.covers.iter().try_for_each(Cover::check)?;
        let own = own_rate(track);
        let rate = canvas.map(|canvas| canvas.rate).or(encoding.rate);
        let rate = rate.unwrap_or(own);
        // New frames come last.
        let first = if rate.per_second() < own.per_second() {
            rate
        } else {
            own
        };
        let size = canvas.map_or_else(|| shape.size(), |canvas| canvas.size);
        let mut encoder = encoder(attempt, size, rate);
        let options = output.options_of(&encoder[1]);
        options.add_picture(&mut encoder, attempt.bitrate.is_some());
        let is_as_it_comes = canvas.is_none() && encoding.rate.is_none();
        if let Some(clock) = track.clock().filter(|_| is_as_it_comes) {
            let tick = format!("{}/{}", clock.seconds, clock.frames);
            encoder.extend(["-enc_time_base:v:0".to_owned(), tick]);
        }
        let mut drawing = Self {
            card: attempt.card,
            stays: false,
            turns_upright: None,
            watching: None,
            filters: String::new(),
            encoder,
        };
        let changes = Changes {
            track,
            clip,
            over,
            rate,
            encoding,
            own: output.options.picture_filters(),
            parts: shot.picked(),
            shows: shot.parts(),
            is_photo: source.is_photo,
            shape,
            canvas,
        };
        if let Some(card) = attempt.card
            && let Some(filters) = changes.in_card(card)
        {
            drawing.stays = true;
            drawing.turns_upright = (track.rotation != 0).then_some(track.index);
            drawing.filters = filters;
        } else {
            let (watching, mut filters) = changes.filters(first, attempt.card)?;
            if let Some(card) = attempt.card {
                filters.extend(card.given());
            } else {
                let pixels = options.pixels().unwrap_or(changes.pixels());
                filters.push(format!("format={pixels}"));
            }
            drawing.watching = watching;
            drawing.filters = filters.join(",");
        }
        Ok(drawing)
    }

    /// FFmpeg's options for the input with the frames.
    pub(super) fn input(&self) -> Vec<String> {
        let options = self.card.map(|card| card.input(self.stays));
        let mut options: Vec<_> = options.into_iter().flatten().map(str::to_owned).collect();
        if let Some(index) = self.turns_upright {
            options.extend([format!("-display_rotation:{index}"), "0".to_owned()]);
        }
        options
    }
}

/// What changes in a picture before it is encoded.
struct Changes<'a> {
    track: &'a PictureTrack,
    clip: &'a Clip,
    /// The files of its overlays.
    over: &'a [Option<VideoSource>],
    /// The one its pictures come at in the end.
    rate: FrameRate,
    encoding: &'a PictureEncoding,
    /// The filters a person wrote.
    own: Vec<String>,
    /// The parts to pick from its frames.
    parts: Option<Run<'a>>,
    /// What it shows of the clip. Empty for all of it.
    shows: &'a [Cut],
    /// Its one frame is there for as long as it shows.
    is_photo: bool,
    shape: Shape,
    canvas: Option<&'a Canvas>,
}

impl Changes<'_> {
    /// The filters for a picture that nothing changes but its size and its frames,
    /// so that it never leaves `card`.
    fn in_card(&self, card: &Card) -> Option<String> {
        let Self {
            track,
            clip,
            encoding,
            shape,
            ..
        } = self;
        let (fewer, more) = encoding
            .rate
            .map_or((None, None), |wanted| rate_filters(track, wanted));
        let range = track.range(clip.brightness);
        let is_cropped = (shape.crop.width, shape.crop.height) != track.size();
        let deinterlaced = track.is_interlaced.then(|| card.deinterlaced());
        let made_upright = (track.rotation != 0).then(|| {
            let direction = upright(track.rotation).filter(|_| !track.is_mirrored)?;
            card.turned(direction)
        });
        let turned = direction(clip.turn, clip.is_mirrored).map(|to| card.turned(to));
        let is_changed = self.canvas.is_some()
            || deinterlaced == Some(None)
            || made_upright == Some(None)
            || turned == Some(None)
            || track.is_rgb()
            || clip.look != Look::NONE
            || !clip.covers.is_empty()
            || !clip.overlays.is_empty()
            || !self.own.is_empty()
            || more.is_some()
            || is_cropped && !card.crops()
            || is_tone_mapped(range, encoding.codec, false);
        if is_changed {
            return None;
        }
        let mut filters = Vec::new();
        filters.extend(deinterlaced.flatten().map(str::to_owned));
        filters.extend(self.parts.map(|parts| parts.filters(track)));
        filters.extend(fewer);
        filters.extend(colors(track, range, shape.shown(clip.turn)));
        if !card.decodes() {
            filters.extend(card.taken());
        }
        filters.extend(made_upright.flatten());
        if is_cropped {
            filters.push(cropped(shape.crop));
        }
        if is_cropped || shape.resized.is_some() || card.decodes() && !card.takes(track) {
            // What is cropped keeps its size until it is told.
            let size = (is_cropped || shape.resized.is_some()).then(|| shape.size());
            filters.push(card.scaled(size));
        }
        filters.extend(turned.flatten());
        if filters.is_empty() {
            filters.push("null".to_owned());
        }
        Some(filters.join(","))
    }

    /// The filters of the run that only watches, if there is one, and those that
    /// make the picture, but for the last, which arranges its pixels. Fewer frames
    /// and fewer pixels come first, so that every filter after them has less to
    /// do. `rate` is that of the frames they get.
    fn filters(
        &self,
        rate: FrameRate,
        card: Option<&Card>,
    ) -> Result<(Option<String>, Vec<String>)> {
        let Self {
            track,
            clip,
            encoding,
            parts,
            shape,
            canvas,
            ..
        } = self;
        let look = &clip.look;
        // The parts of a picture to steady are made one by one: no frame of one
        // reaches the next.
        let has_memory = look.has_memory() && !look.is_steady;
        let mut watching = None;
        let pixels = self.pixels();
        let range = track.range(clip.brightness);
        let light = look.colors(match pixels {
            "yuv420p" => "yuv420p10le",
            "yuva444p10le" => "yuv444p10le",
            deep => deep,
        });
        let mut filters = Vec::new();
        if track.is_interlaced {
            filters.push("bwdif=mode=send_frame:deint=interlaced".to_owned());
        }
        let is_recolored = !look.effects.is_empty() || !light.is_empty();
        let is_named = is_told(&track.matrix) || track.is_rgb() || range != Range::Standard;
        if is_recolored && !is_named {
            // Filters in RGB would take it for BT.601, which players do not in
            // a high definition video.
            filters.push(format!("setparams=colorspace={}", track.known_colors().0));
        }
        if has_memory {
            // Else a frame would remember what the cut took out before it.
            filters.extend(look.effects());
        }
        filters.extend(parts.map(|parts| parts.filters(track)));
        let (fewer, more) = match canvas {
            // It gives them all their frames at the end.
            Some(_) => (Some(format!("fps={}/{}", rate.frames, rate.seconds)), None),
            None => encoding
                .rate
                .map_or((None, None), |wanted| rate_filters(track, wanted)),
        };
        filters.extend(fewer);
        if !has_memory && !look.effects.is_empty() {
            if look.is_steady {
                watching = Some(watched(&filters));
                // Covers move with the picture, or they would uncover something.
                let mut under = self.under(range, track.size());
                if under.range == Range::Standard && !track.is_rgb() {
                    // Those of a film are not of one kind yet.
                    under.matrix = track.known_colors().0;
                }
                let whole = Area::whole(track.size());
                filters.extend(self.hidden(&under, &whole));
                filters.push(steadied(rate, pixels));
            }
            filters.extend(look.effects());
        }
        if (shape.crop.width, shape.crop.height) != track.size() {
            filters.push(cropped(shape.crop));
        }

        let mut size = shape.resized;
        let sized = |(width, height)| format!("w={width}:h={height}");
        let is_even = shape.crop.width % 2 == 0 && shape.crop.height % 2 == 0;
        // zscale would leave the pixels of a JPEG marked as full.
        let is_squeezed = canvas.is_some() && track.is_full && !track.is_rgb();
        let is_tone_mapped = is_tone_mapped(range, encoding.codec, canvas.is_some());
        let mut standard = canvas
            .filter(|_| range == Range::Standard)
            .and_then(|_| standard_colors(track));
        if standard.is_none() {
            filters.extend(colors(track, range, shape.shown(clip.turn)));
        } else if shape.is_enlarged() && is_even && !is_squeezed {
            filters.extend(standard.take());
        }
        let is_changed = !light.is_empty() || look.is_steady;
        if !is_tone_mapped || is_changed {
            let range = is_squeezed.then(|| "out_range=tv".to_owned());
            let options: Vec<_> = size.take().map(sized).into_iter().chain(range).collect();
            if !options.is_empty() {
                filters.push(format!("scale={}", options.join(":")));
            }
            if is_squeezed && let Some(kind) = track.pixels.strip_prefix("yuvj") {
                filters.push(format!("format=yuv{kind}"));
            }
        }
        filters.extend(standard);
        if range == Range::Standard && track.is_rgb() {
            filters.push("zscale=min=709:m=709:tin=709:t=709:pin=709:p=709:r=tv".to_owned());
        }
        let is_watched_small = look.is_steady && watching.is_none();
        if is_watched_small {
            watching = Some(watched(&filters));
        }
        filters.extend(light);
        if is_tone_mapped {
            let mapped = card.and_then(|card| card.tone_map(size));
            filters.push(mapped.unwrap_or_else(|| {
                let size = size.map_or_else(String::new, |size| sized(size) + ":");
                format!(
                    "zscale={size}t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,\
                     tonemap=tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv,\
                     format=yuv420p"
                )
            }));
            filters.push(FORGET_LIGHT_LEVELS.to_owned());
        }
        let made = if is_tone_mapped {
            Range::Standard
        } else {
            range
        };
        if !look.is_steady || is_watched_small {
            let area = Area {
                crop: shape.crop,
                of: track.size(),
            };
            let under = self.under(made, shape.size());
            filters.extend(self.hidden(&under, &area));
        }
        if is_watched_small {
            filters.push(steadied(rate, pixels));
        }
        filters.extend(direction(clip.turn, clip.is_mirrored).map(turned));
        filters.extend(more);
        let overlaid = self.overlaid(made)?;
        if let Some(canvas) = canvas {
            filters.extend(self.own.iter().cloned());
            filters.extend(canvas.filters(shape.shown(clip.turn)));
            filters.extend(overlaid);
        } else {
            filters.extend(overlaid);
            filters.extend(self.own.iter().cloned());
        }
        Ok((watching, filters))
    }

    /// The filters that hide parts of the picture, of which `area` is left.
    fn hidden(&self, under: &Under<'_>, area: &Area) -> Option<String> {
        let covers = &self.clip.covers;
        let filters = hidden(covers, under, area, self.shows)?;
        let canvas = self.canvas.filter(|_| self.is_photo);
        let canvas = canvas.filter(|_| come_and_go(covers, self.shows));
        Some(match canvas {
            Some(canvas) => format!("{},{filters}", canvas.whole_length()),
            None => filters,
        })
    }

    /// The filters for what is laid over the picture, which is in `range`.
    fn overlaid(&self, range: Range) -> Result<Option<String>> {
        let size = self
            .canvas
            .map_or_else(|| self.shape.shown(self.clip.turn), |canvas| canvas.size);
        let filling = |video: &VideoSource, size: (u32, u32), seconds: f64| {
            filling(video, size, self.rate, seconds, self.encoding)
        };
        let under = self.under(range, size);
        laid(&self.clip.overlays, self.over, &under, self.shows, &filling)
    }

    /// The picture that something goes on, which is in `range` and of `size`.
    fn under(&self, range: Range, size: (u32, u32)) -> Under<'_> {
        let Self {
            track,
            clip,
            canvas,
            ..
        } = self;
        let (told, _) = track.known_colors();
        let was_mapped = range != track.range(clip.brightness);
        let matrix = if range != Range::Standard {
            if is_told(&track.matrix) {
                told
            } else {
                "bt2020nc"
            }
        } else if canvas.is_some() || was_mapped || track.is_rgb() {
            "bt709"
        } else {
            told
        };
        Under {
            size,
            pixels: self.pixels(),
            matrix,
            is_limited: !track.is_full && !track.is_rgb(),
            range,
        }
    }

    /// The clips of a film have to match, whatever they are.
    fn pixels(&self) -> &'static str {
        pixels(self.track.is_deep() && self.canvas.is_none(), self.encoding)
    }
}

/// Names the colors of a picture of `track` that becomes of `size`, where the
/// file or the players would tell others.
fn colors(track: &PictureTrack, range: Range, size: (u32, u32)) -> Option<String> {
    if range == Range::Standard {
        guessed_colors(track, size)
    } else {
        Some(high_colors(track, range))
    }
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
/// drops some, or one for the end that adds some, blended from those beside them.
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
    } else if is_steady {
        (None, Some(format!("framerate=fps={name}")))
    } else {
        // One that stays for seconds would fade into the next all that time.
        (None, drop)
    }
}

impl PictureTrack {
    /// The rate that its times fit, where a picture stays until something moves, as
    /// in the recording of a screen. FFmpeg would move each frame to where one of
    /// the mean rate is, seconds away.
    fn clock(&self) -> Option<FrameRate> {
        let (mean, marked) = (self.mean_rate?, self.marked_rate?);
        let stays = marked.per_second() > 2.0 * mean.per_second();
        let finest = FrameRate {
            frames: 1000,
            seconds: 1,
        };
        stays.then_some(if marked.per_second() > finest.per_second() {
            finest
        } else {
            marked
        })
    }

    /// The matrix and the primaries a player takes it to have.
    pub(super) fn known_colors(&self) -> (&str, &str) {
        let (matrix, primaries) = guess(self.stored);
        let primaries = match self.matrix.as_str() {
            "bt709" => "bt709",
            wide if wide.starts_with("bt2020") => "bt2020",
            _ => primaries,
        };
        let told = |name: &'_ str| is_told(name);
        (
            if told(&self.matrix) {
                &self.matrix
            } else {
                matrix
            },
            if told(&self.primaries) {
                &self.primaries
            } else {
                primaries
            },
        )
    }

    /// Give a photo that names no primaries those of sRGB, which players do not
    /// guess from the size of a photo as they do for a video.
    pub(super) fn name_photo_colors(&mut self) {
        if !is_told(&self.primaries) {
            self.primaries = "bt709".into();
        }
    }
}

/// The filters that make a standard picture that fills `size` of `video`, as its
/// file has it, at no more than `rate` and for `seconds`.
fn filling(
    video: &VideoSource,
    (width, height): (u32, u32),
    rate: FrameRate,
    seconds: f64,
    encoding: &PictureEncoding,
) -> Result<String> {
    let track = &video.picture;
    let own = own_rate(track);
    let rate = if rate.per_second() < own.per_second() {
        rate
    } else {
        own
    };
    let even = |side: u32| side.next_multiple_of(2);
    let canvas = Canvas {
        size: (even(width), even(height)),
        rate,
        fill: Fill::Covering,
        frames: (seconds * rate.per_second()).ceil() as u64,
    };
    let clip = Clip {
        fill: Fill::Covering,
        ..Clip::new(PathBuf::new())
    };
    let changes = Changes {
        track,
        clip: &clip,
        over: &[],
        rate,
        encoding,
        own: Vec::new(),
        parts: None,
        shows: &[],
        is_photo: false,
        shape: Shape::on(&canvas, track, &clip)?,
        canvas: Some(&canvas),
    };
    let (_, filters) = changes.filters(rate, None)?;
    let mut upright = Vec::from_iter(stored_turn(track).map(turned));
    upright.extend(filters);
    Ok(upright.join(","))
}

/// Where the picture of `track` is turned to by a player, as FFmpeg names it.
fn stored_turn(track: &PictureTrack) -> Option<&'static str> {
    match (track.rotation.rem_euclid(360), track.is_mirrored) {
        (0, true) => Some("vflip"),
        (90, true) => Some("clock_flip"),
        (180, true) => Some("hflip"),
        (270, true) => Some("cclock_flip"),
        (rotation, _) => upright(rotation),
    }
}

/// Whether a color property has a value a player can use.
fn is_told(name: &str) -> bool {
    !matches!(name, "" | "unknown" | "reserved")
}

/// Names the colors `track` does not name, where players would guess others for
/// a picture of `size`.
fn guessed_colors(track: &PictureTrack, size: (u32, u32)) -> Option<String> {
    let has_matrix = is_told(&track.matrix);
    let is_ambiguous = matches!(track.matrix.as_str(), "smpte170m" | "bt470bg");
    if track.is_rgb() || has_matrix && !is_ambiguous {
        // Players take the primaries that go with the matrix.
        return None;
    }
    let (before, after) = (guess(track.stored), guess(size));
    let mut named = Vec::new();
    if !has_matrix && before.0 != after.0 {
        named.push(format!("colorspace={}", before.0));
    }
    if !is_told(&track.primaries) && before.1 != after.1 {
        named.push(format!("color_primaries={}", before.1));
    }
    (!named.is_empty()).then(|| format!("setparams={}", named.join(":")))
}

/// The matrix and the primaries players take a picture to have by its size.
fn guess((width, height): (u32, u32)) -> (&'static str, &'static str) {
    if width >= 1280 || height > 576 {
        return ("bt709", "bt709");
    }
    match height {
        576 => ("bt470bg", "bt470bg"),
        480 | 486 => ("smpte170m", "smpte170m"),
        _ => ("smpte170m", "bt709"),
    }
}

/// Names the colors of a picture with a high range, which reach the filters
/// without a name when only the container or the person told them.
fn high_colors(track: &PictureTrack, range: Range) -> String {
    let told = |name: &str, usual: &str| if is_told(name) { name } else { usual }.to_owned();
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

fn cropped(crop: Crop) -> String {
    let Crop {
        left,
        top,
        width,
        height,
    } = crop;
    format!("crop={width}:{height}:{left}:{top}:exact=1")
}

/// Where a picture is turned to, as FFmpeg names it.
fn direction(turn: Turn, is_mirrored: bool) -> Option<&'static str> {
    match (turn, is_mirrored) {
        (Turn::None, false) => None,
        (Turn::None, true) => Some("hflip"),
        (Turn::Right, false) => Some("clock"),
        (Turn::Right, true) => Some("cclock_flip"),
        (Turn::Half, false) => Some("reversal"),
        (Turn::Half, true) => Some("vflip"),
        (Turn::Left, false) => Some("cclock"),
        (Turn::Left, true) => Some("clock_flip"),
    }
}

/// Where a picture that its file turns `rotation` degrees counterclockwise is
/// turned to.
fn upright(rotation: i32) -> Option<&'static str> {
    let turn = match rotation.rem_euclid(360) {
        90 => Turn::Left,
        180 => Turn::Half,
        270 => Turn::Right,
        _ => return None,
    };
    direction(turn, false)
}

/// The filter that turns a picture to `direction`.
fn turned(direction: &str) -> String {
    match direction {
        "hflip" | "vflip" => direction.to_owned(),
        "reversal" => "hflip,vflip".to_owned(),
        _ => format!("transpose={direction}"),
    }
}

/// How the pixels of a picture are arranged, whose source `is_deep` or has no
/// more than 256 levels of each color.
fn pixels(is_deep: bool, encoding: &PictureEncoding) -> &'static str {
    match (encoding.codec, encoding.quality) {
        (PictureCodec::ProRes, Quality::Highest) => "yuva444p10le",
        (PictureCodec::ProRes, _) => "yuv422p10le",
        (codec, _) if becomes_deep(is_deep, codec) => "yuv420p10le",
        _ => "yuv420p",
    }
}

/// The options that encode pictures of `size` at `rate`.
fn encoder(attempt: &Attempt<'_>, size: (u32, u32), rate: FrameRate) -> Vec<String> {
    let encoding = &attempt.encoding;
    let begins_again = attempt.begins_every.is_some();
    // For FFmpeg the rate of a picture with uneven frames, as phones record, is
    // that of its shortest one. By it these encoders give each frame too few
    // bits, and mark the file with a level that televisions refuse.
    let FrameRate { frames, seconds } = rate;
    let by_quality = |values: [u8; 6]| values[encoding.quality as usize].to_string();
    let by_speed = |names: [&str; 4]| names[encoding.speed as usize].to_owned();
    let mut options: Vec<(&str, String)> = match encoding.codec {
        _ if let Some(card) = attempt.card => card.encoder(attempt, h264_level(size, rate)),
        PictureCodec::H264 => vec![
            ("-c:v:0", "libx264".to_owned()),
            (
                "-preset:v:0",
                by_speed(["faster", "medium", "slow", "veryslow"]),
            ),
            ("-crf:v:0", by_quality([18, 21, 24, 27, 30, 33])),
            ("-profile:v:0", "high".to_owned()),
            ("-level:v:0", h264_level(size, rate).to_string()),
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
    if let Some(bitrate) = attempt.bitrate.filter(|_| attempt.card.is_none()) {
        // VP9 takes both, and then does not pass the quality either.
        options.retain(|(option, _)| match *option {
            "-b:v:0" => false,
            "-crf:v:0" => encoding.codec == PictureCodec::Vp9,
            _ => true,
        });
        options.push(("-b:v:0", bitrate.mean().to_string()));
        if matches!(encoding.codec, PictureCodec::H264 | PictureCodec::Hevc) {
            options.push(("-maxrate:v:0", bitrate.most().to_string()));
            options.push(("-bufsize:v:0", bitrate.buffer().to_string()));
        }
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

/// Ten times the lowest level that takes pictures of `size` at `rate`. Televisions
/// refuse a file marked above what they decode, and x264 keeps to the frames
/// a level lets it look back to only when it is told.
pub(super) fn h264_level(size: (u32, u32), rate: FrameRate) -> u32 {
    /// Ten times the level, macroblocks in a frame and in a second (ITU-T H.264, table A-1).
    const LEVELS: [(u32, u64, u64); 10] = [
        (31, 3600, 108_000),
        (32, 5120, 216_000),
        (41, 8192, 245_760),
        (42, 8704, 522_240),
        (50, 22_080, 589_824),
        (51, 36_864, 983_040),
        (52, 36_864, 2_073_600),
        (60, 139_264, 4_177_920),
        (61, 139_264, 8_355_840),
        (62, 139_264, 16_711_680),
    ];
    let blocks = u64::from(size.0.div_ceil(16)) * u64::from(size.1.div_ceil(16));
    // A phone's 30 frames come out as 30.0001, which must not raise the level.
    let each_second = blocks * u64::from(rate.frames) / u64::from(rate.seconds);
    LEVELS
        .iter()
        .find(|(_, frame, second)| blocks <= *frame && each_second <= *second)
        .map_or(62, |(level, ..)| *level)
}
