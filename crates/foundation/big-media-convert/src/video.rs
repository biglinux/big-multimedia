//! Whole videos converted: the picture encoded or copied, and
//! everything else in the file kept wherever the new one has a place for it.
//!
//! [`VideoEntry::outlook`] tells what a conversion would leave behind before it
//! runs, and an original never leaves for a file that lost something nobody
//! accepted.
//!
//! - `source`, `streams`, `outlook`: what a video holds, which tracks go along, and
//!   what would be lost.
//! - `names`, `preset`: the formats and codecs by the names files use, and shared
//!   choices.
//! - `command`: the FFmpeg runs that write one video, and the check of the result.
//! - `picture`, `borders`, `look`, `cover`, `overlay`: the filters of the picture.
//! - `sound`, `subtitles`: the other tracks.
//! - `kept`, `parts`, `film`, `packets`: cuts, and videos joined into one.
//! - `card`, `options`: encoding on a video card, and FFmpeg options a person adds.
//! - `limit`, `estimate`: keeping under a size, and guessing it before.
//! - `queue`: the videos of a job in turn, and removing their originals.
//! - `still`: one picture of the new video.

mod borders;
mod card;
mod command;
mod cover;
mod estimate;
mod film;
mod kept;
mod limit;
mod look;
pub mod names;
mod options;
mod outlook;
mod overlay;
mod packets;
mod parts;
mod picture;
mod preset;
mod queue;
mod sound;
mod source;
mod still;
mod streams;
mod subtitles;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use big_media_data::i18n::{i18n, language_name};
use serde::{Deserialize, Serialize};

pub use card::{CardMaker, VideoCard, video_cards};
pub use cover::{Cover, Place, cover_filters};
pub use estimate::{Estimate, estimate_videos};
pub use look::{Look, PictureEffect, check_table, table_filters};
pub use options::FfmpegOptions;
pub use outlook::{NewPicture, Outlook};
pub use overlay::{Overlay, OverlayKind};
pub use preset::{About, Preset, PresetAudio, PresetVideo, preset_text, renamed_preset};
pub use queue::{ConvertedVideo, EncodedBy, Removal, convert_videos, remove_sources};
pub use source::{SubtitleTrack, VideoSource};
pub(crate) use source::{marked_turn, turn_options};

use crate::error::Result;
use crate::filters::{Chain, invalid};
use crate::job::{Channels, Cuts, Effects};
use crate::media::Cut;

/// Everything one press of Convert does to videos.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoJob {
    /// The videos, in queue order.
    pub entries: Vec<VideoEntry>,
    /// Whether damage in a video has to be found, as the original may leave for
    /// the new one.
    pub finds_damage: bool,
}

/// A video, or several and photos, and the file they become.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoEntry {
    /// The video the file is made from; the first one of a film.
    pub clip: Clip,
    /// What more the file shows, if it is a film.
    pub film: Option<Film>,
    /// A song under its sound, or in the place of the sound it does not have.
    pub music: Option<Music>,
    /// The file it becomes.
    pub output: VideoOutput,
    /// What the person agreed to lose. Any other loss keeps the original.
    pub accepted: BTreeSet<Loss>,
}

impl VideoEntry {
    /// The video at `path`, with nothing changed but what `output` says.
    #[must_use]
    pub fn new(path: PathBuf, output: VideoOutput) -> Self {
        Self {
            clip: Clip::new(path),
            film: None,
            music: None,
            output,
            accepted: BTreeSet::new(),
        }
    }

    /// Everything the file shows, in order.
    fn clips(&self) -> impl Iterator<Item = &Clip> {
        std::iter::once(&self.clip).chain(self.film.iter().flat_map(|film| &film.then))
    }

    /// Whether other sound goes along with its own.
    fn adds_sound(&self) -> bool {
        let mut overlays = self.clips().flat_map(|clip| &clip.overlays);
        self.music.is_some() || overlays.any(|overlay| overlay.volume() > 0.0)
    }

    /// Whether something runs over a sound before it is encoded.
    fn changes_sound(&self) -> bool {
        self.adds_sound()
            || self.output.changes_sound()
            || self.clips().any(|clip| clip.effects != Effects::NONE)
    }
}

/// A video or a photo, and what changes in it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    /// Absolute path.
    #[serde(with = "crate::paths")]
    pub path: PathBuf,
    /// Taken from the picture as it is shown, before any other change.
    pub crop: Option<Crop>,
    /// The crop leaves only black borders out.
    pub is_borderless: bool,
    /// How far the picture turns.
    pub turn: Turn,
    /// Left and right change places, after the turn.
    pub is_mirrored: bool,
    /// The brightness scale the picture was made in.
    pub brightness: Brightness,
    /// Its effects, light and colors.
    pub look: Look,
    /// Seconds after its own time at which the sound is wanted, -10 to 10.
    pub sound_delay: f64,
    /// What changes in its sound alone. The volume comes last, on top of the
    /// standard one. The speed is that of the picture, which has to stay.
    pub effects: Effects,
    /// Marked parts, in the order they were marked. Empty converts all of it.
    /// Those of a photo say how long it is shown.
    pub cuts: Vec<Cut>,
    /// Indexes of the sounds and subtitles that stay behind.
    pub left_out: BTreeSet<u32>,
    /// How it is brought to the shape of a film.
    pub fill: Fill,
    /// What is hidden in its picture.
    pub covers: Vec<Cover>,
    /// Pictures over it once all else has changed, the last above the others.
    pub overlays: Vec<Overlay>,
}

impl Clip {
    /// All of what is at `path`, as it is.
    #[must_use]
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            crop: None,
            is_borderless: false,
            turn: Turn::None,
            is_mirrored: false,
            brightness: Brightness::AsWritten,
            look: Look::NONE,
            sound_delay: 0.0,
            effects: Effects::NONE,
            cuts: Vec::new(),
            left_out: BTreeSet::new(),
            fill: Fill::Whole,
            covers: Vec::new(),
            overlays: Vec::new(),
        }
    }

    /// Whether its picture changes in more than its turn and length.
    pub(crate) fn changes_picture(&self) -> bool {
        self.crop.is_some()
            || self.is_mirrored
            || self.look != Look::NONE
            || !self.covers.is_empty()
            || !self.overlays.is_empty()
    }
}

/// How a picture gets the shape of a film where it has another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fill {
    /// All of it shows, before a blurred copy of itself.
    Whole,
    /// It covers the film, and what does not fit is left out on both sides.
    Covering,
}

/// What makes one video of several clips, or of a photo.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Film {
    /// The clips after the first.
    pub then: Vec<Clip>,
    /// Width and height that every clip is brought to, at most those of the
    /// output.
    pub size: (u32, u32),
    /// The rate every clip is brought to.
    pub rate: FrameRate,
}

/// A song that is heard along with a video and fades away at its end. The
/// original of a video that has one is never removed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Music {
    /// Absolute path.
    #[serde(with = "crate::paths")]
    pub path: PathBuf,
    /// 1 is as it was recorded; from 0 to 2.
    pub volume: f64,
    /// Whether it makes room while someone speaks.
    pub is_lower_under_voices: bool,
    /// Whether it begins again when it ends before the video.
    pub repeats: bool,
    /// The second of the new video at which it begins.
    #[serde(default)]
    pub starts: f64,
    /// The second of the new video by which it is over, where that is before
    /// the end.
    #[serde(default)]
    pub ends: Option<f64>,
}

impl Music {
    /// When it is heard in a video of `seconds` seconds, unless that ends
    /// earlier than the song begins.
    #[must_use]
    pub fn heard(&self, seconds: f64) -> Cut {
        Cut {
            start: self.starts,
            stop: self.ends.map_or(seconds, |ends| ends.min(seconds)),
        }
    }

    fn is_valid(&self) -> bool {
        (0.0..=2.0).contains(&self.volume) && self.heard(f64::MAX).is_valid()
    }
}

/// The part of a picture to keep, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Crop {
    /// Pixels left out at the left.
    pub left: u32,
    /// Pixels left out at the top.
    pub top: u32,
    /// Width of what stays.
    pub width: u32,
    /// Height of what stays.
    pub height: u32,
}

/// A turn of the whole picture, clockwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Turn {
    /// As it is.
    None,
    /// By 90°.
    Right,
    /// By 180°.
    Half,
    /// By 270°.
    Left,
}

/// What the numbers of a picture mean in light. Some recordings do not say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Brightness {
    /// What the file says; standard when it says nothing.
    AsWritten,
    /// Standard range.
    Standard,
    /// High range as in HDR10 (SMPTE ST 2084).
    Pq,
    /// High range as broadcast (ARIB STD-B67).
    Hlg,
}

/// How a new file is written.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoOutput {
    /// The kind of file.
    pub format: VideoFormat,
    /// The picture in it.
    pub picture: Picture,
    /// What encodes it.
    pub encoder: Encoder,
    /// The processor decodes the source even for a video card, since some cards
    /// do it wrong.
    pub is_decoded_apart: bool,
    /// Its sound tracks.
    pub sound: Sound,
    /// What changes in them. Their speed is that of the picture, which has to
    /// stay.
    pub effects: Effects,
    /// Its subtitles.
    pub subtitles: Subtitles,
    /// What the marked parts of the video are for.
    pub marked: Cuts,
    /// An existing folder; `None` writes beside each source.
    #[serde(with = "crate::paths::optional")]
    pub folder: Option<PathBuf>,
    /// The new file's name without its extension; `None` takes the source's.
    #[serde(with = "crate::paths::optional")]
    pub name: Option<PathBuf>,
    /// The size that no new file may pass.
    pub limit: Option<SizeLimit>,
    /// More for FFmpeg. They win over all of the above but the size.
    pub options: FfmpegOptions,
    /// More for one encoder of the picture, by its name in FFmpeg. They win over
    /// the options for all.
    pub encoder_options: BTreeMap<String, FfmpegOptions>,
}

impl VideoOutput {
    fn chain(&self) -> Result<Chain> {
        if self.effects.speed != 1.0 {
            return Err(invalid());
        }
        let mut chain = Chain::new(&self.effects)?;
        let filters = if chain.denoiser.is_some() {
            &mut chain.last
        } else {
            &mut chain.first
        };
        filters.extend(self.options.sound_filters());
        Ok(chain)
    }

    /// The options for the encoder `name` of the picture.
    fn options_of(&self, name: &str) -> FfmpegOptions {
        let own = self.encoder_options.get(name).cloned();
        self.options.clone().then(own.unwrap_or_default())
    }

    /// Whether options of the person may leave a part of the source out.
    fn may_leave_out(&self) -> bool {
        let of_encoders = self.encoder_options.values();
        (of_encoders.chain([&self.options])).any(FfmpegOptions::may_leave_out)
    }

    /// Whether something runs over the sound before it is encoded.
    fn changes_sound(&self) -> bool {
        self.effects != Effects::NONE || !self.options.sound_filters().is_empty()
    }
}

/// How large a new file may be. Subtitles beside it do not count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SizeLimit {
    /// In bytes.
    pub bytes: u64,
    /// What gives way in a video that would be larger.
    pub fitting: Fitting,
}

/// How a video gets under a [`SizeLimit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fitting {
    /// The picture loses detail, then gets smaller, and a video too long even
    /// for that becomes several files. Under a large limit a picture that can
    /// be copied stays as it is, in several files.
    Automatic,
    /// The picture loses detail and nothing else.
    Detail,
    /// The video becomes several files, which begin at key frames.
    Files,
}

/// The kind of file to write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoFormat {
    /// MPEG-4: opens almost everywhere.
    Mp4,
    /// `QuickTime`, for editors.
    Mov,
    /// Matroska: holds every kind of track.
    Mkv,
    /// For the web.
    Webm,
}

/// What encodes the picture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Encoder {
    /// The video card that does it best, or the processor where none can.
    Automatic,
    /// The processor. It takes longer and more power, for a smaller file.
    Processor,
    /// The video card at this render node, such as `/dev/dri/renderD128`.
    Card(#[serde(with = "crate::paths")] PathBuf),
}

/// What becomes of the picture.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Picture {
    /// Copied as it is, without loss.
    Kept,
    /// Encoded again, unless it already is as wanted.
    Encoded(PictureEncoding),
}

/// How a picture is encoded.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PictureEncoding {
    /// The codec.
    pub codec: PictureCodec,
    /// H.264 becomes H.265 in a picture larger than Full HD, which televisions
    /// only take so.
    pub is_large_in_hevc: bool,
    /// Encode a picture that already is as wanted, too.
    pub is_forced: bool,
    /// How close to the source it stays.
    pub quality: Quality,
    /// How long the encoder may search for a smaller file.
    pub speed: Speed,
    /// Longer and shorter side of the largest picture wanted. It keeps its
    /// shape, and a smaller one keeps its size.
    pub fit: Option<(u32, u32)>,
    /// `None` keeps the source's.
    pub rate: Option<FrameRate>,
}

/// A picture codec to encode with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PictureCodec {
    /// H.264, in 8 bits: opens almost everywhere.
    H264,
    /// H.265, in 10 bits for a source of more than 8.
    Hevc,
    /// AV1, in 10 bits.
    Av1,
    /// VP9, in 8 bits.
    Vp9,
    /// Apple `ProRes`, large and quick to edit.
    ProRes,
}

/// How close to the source the picture stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Quality {
    /// For keeping.
    Highest,
    /// Hard to tell from the source.
    High,
    /// For watching.
    Medium,
    /// For a small screen.
    Low,
    /// Visibly simpler.
    Lower,
    /// The smallest file.
    Lowest,
}

/// How long the encoder may take.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Speed {
    /// The quickest that is still worth it.
    Fast,
    /// A smaller file in about twice the time.
    Medium,
    /// For a few videos.
    Slow,
    /// For keeping, left to run overnight.
    Slowest,
}

/// Frames per second as a fraction, such as 30000/1001.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameRate {
    /// Frames in [`Self::seconds`].
    pub frames: u32,
    /// Seconds they last, not 0.
    pub seconds: u32,
}

impl FrameRate {
    /// In frames a second.
    const MOST: f64 = 240.0;

    /// `rate` frames per second, from 1 to 240. 23.976, 29.97 and 59.94 are
    /// short for 1000 / 1001 of a whole rate.
    #[must_use]
    pub fn from_decimal(rate: f64) -> Option<Self> {
        if !(1.0..=Self::MOST).contains(&rate) {
            return None;
        }
        let of = |frames: f64, seconds| Self {
            frames: frames as u32,
            seconds,
        };
        let television = (rate * 1.001).round();
        Some(if rate.fract() == 0.0 {
            of(rate, 1)
        } else if (rate - television / 1.001).abs() < 0.005 {
            of(television * 1000.0, 1001)
        } else {
            of((rate * 1000.0).round(), 1000)
        })
    }

    fn is_valid(self) -> bool {
        self.seconds > 0 && (1.0..=Self::MOST).contains(&self.per_second())
    }

    /// In frames.
    #[must_use]
    pub fn per_second(self) -> f64 {
        f64::from(self.frames) / f64::from(self.seconds)
    }

    /// The one of fewer frames.
    fn slower(self, other: Self) -> Self {
        if self.per_second() < other.per_second() {
            self
        } else {
            other
        }
    }

    /// Whether a person would see another rate: 29.97 and 30 are one.
    fn differs(self, other: Self) -> bool {
        (self.per_second() / other.per_second() - 1.0).abs() > 0.005
    }
}

/// What becomes of the sound tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Sound {
    /// Copied as they are, except where the format cannot hold one.
    Kept,
    /// Encoded again.
    Encoded(SoundEncoding),
    /// Left out.
    None,
}

/// How sound is encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoundEncoding {
    /// The codec.
    pub codec: SoundCodec,
    /// In kbit/s for each track; `None` takes what its channels need.
    pub bitrate: Option<u32>,
    /// `None` keeps the source's.
    pub channels: Option<Channels>,
}

/// A sound codec to encode with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SoundCodec {
    /// AAC.
    Aac,
    /// Opus.
    Opus,
    /// Dolby Digital, for receivers and older televisions.
    Ac3,
}

/// What becomes of the subtitles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Subtitles {
    /// Tracks of the new file.
    Inside,
    /// Text files beside it.
    Beside,
    /// Text files, and no video.
    Alone,
    /// Left out.
    None,
}

/// Something the source has and the new file does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Loss {
    /// The high dynamic range of the picture, turned into a standard one.
    HighDynamicRange,
    /// The brightness Dolby Vision or HDR10+ ask for in each scene.
    SceneBrightness,
    /// What shows through the picture.
    Transparency,
    /// Levels of each color past 256, which an effect does not know.
    FineShades,
    /// What an effect covers, blurs or turns into another color.
    UnderEffects,
    /// The picture as it was, which was to stay so but cannot be cut, joined or
    /// changed as asked without encoding it again.
    PictureAsItWas,
    /// Pictures after the first, and tracks FFmpeg cannot read.
    OtherTracks,
    /// All of the sound, which the job leaves out.
    Sound,
    /// The sound track at this index as it was: the format has no place for it
    /// or the size no room, so it is encoded again.
    SoundAsItWas(u32),
    /// The sound track at this index, which the person left out.
    SoundTrack(u32),
    /// The subtitles at this index: the job leaves them out, or they are
    /// pictures and the format takes only text.
    Subtitles(u32),
    /// Colors, fonts and places of the subtitles at this index.
    SubtitleStyle(u32),
    /// The subtitles of the clips of a film.
    FilmSubtitles,
    /// The sound tracks after the first of a clip of a film.
    FilmSounds,
    /// Fonts and other attached files.
    Attachments,
    /// Artwork.
    Covers,
    /// The timecode of a camera.
    Timecode,
    /// What else a camera recorded, such as where it was and how it moved.
    CameraData,
}

impl Loss {
    /// `losses` in words, each sentence once, for a video with these
    /// `subtitles`.
    #[must_use]
    pub fn all_told<'a>(
        losses: impl IntoIterator<Item = &'a Self>,
        subtitles: &[SubtitleTrack],
    ) -> Vec<String> {
        let mut told = Vec::new();
        for loss in losses {
            let loss = loss.told(subtitles);
            if !told.contains(&loss) {
                told.push(loss);
            }
        }
        told
    }

    /// What it is in words, for a video with these `subtitles`.
    fn told(self, subtitles: &[SubtitleTrack]) -> String {
        let language = |stream: u32| {
            let track = subtitles.iter().find(|track| track.stream == stream);
            track.and_then(|track| language_name(&track.language))
        };
        let of_subtitles = |stream, named: String, unnamed: String| match language(stream) {
            Some(language) => named.replace("{language}", &language),
            None => unnamed,
        };
        match self {
            Self::HighDynamicRange => i18n("The high brightness (HDR) became standard."),
            Self::SceneBrightness => {
                i18n("The brightness that Dolby Vision or HDR10+ ask for in each scene is gone.")
            }
            Self::Transparency => i18n("What was transparent is not any more."),
            Self::FineShades => i18n("Some fine shades of color are gone."),
            Self::UnderEffects => i18n("The effects took some of what the picture showed."),
            Self::PictureAsItWas => {
                i18n("The picture was encoded again: a copy could not have these changes.")
            }
            Self::OtherTracks => i18n("Other pictures or tracks of the video are not in it."),
            Self::Sound => i18n("There is no sound."),
            Self::SoundAsItWas(_) => i18n("A sound track was encoded again."),
            Self::SoundTrack(_) => i18n("A sound track was left out."),
            Self::Subtitles(stream) => of_subtitles(
                stream,
                i18n("The subtitles in {language} are not in it."),
                i18n("Some subtitles are not in it."),
            ),
            Self::SubtitleStyle(stream) => of_subtitles(
                stream,
                i18n("The subtitles in {language} lost their colors, fonts and places."),
                i18n("Some subtitles lost their colors, fonts and places."),
            ),
            Self::FilmSubtitles => i18n("The subtitles of the joined videos are not in it."),
            Self::FilmSounds => i18n("Of each joined video, only one sound track is in it."),
            Self::Attachments => i18n("Attached files, such as fonts, are not in it."),
            Self::Covers => i18n("Its cover is not in it."),
            Self::Timecode => i18n("The camera's timecode is not in it."),
            Self::CameraData => i18n("What else the camera recorded is not in it."),
        }
    }
}
