//! What the person chose, under the keys of the program before this one.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use big_audio_effects::equalizer::EQ_BAND_COUNT;
use big_audio_effects::noise_reduction::NoiseModel;
use big_converter_ui::settings_file::{self, Values};
use big_media_convert::{
    CardMaker, Channels, CutUse, Cuts, Effects, Encoder, FfmpegOptions, Fitting, FrameRate, Noise,
    Originals, Picture, PictureCodec, PictureEncoding, Quality, SizeLimit, Sound, SoundCodec,
    SoundEncoding, Speed, Subtitles, VideoCard, VideoFormat, VideoOutput,
};

use serde::{Deserialize, Serialize};

use crate::presets::Listed;

/// The key of the preset in use, by its id.
pub const PRESET: &str = "active-preset";
/// The key of [`Choices::options`].
pub const OPTIONS: &str = "additional-options";
/// The gains the equalizer's sliders reach, in dB.
const MOST_GAIN: f64 = 12.0;
/// The noise models by their number in the file, and the attenuation in dB that
/// is all of the strength in it.
const NOISE_MODELS: [(NoiseModel, f64); 2] = [
    (NoiseModel::DeepFilterNet3, 24.0),
    (NoiseModel::DpdfNet2, 48.0),
];

/// Codecs in the order they are offered, under the names of the file.
pub const CODECS: [(PictureCodec, &str); 5] = [
    (PictureCodec::H264, "h264"),
    (PictureCodec::Hevc, "h265"),
    (PictureCodec::Av1, "av1"),
    (PictureCodec::Vp9, "vp9"),
    (PictureCodec::ProRes, "prores"),
];
/// Formats in the order they are offered, which is their number in the file.
pub const FORMATS: [VideoFormat; 4] = [
    VideoFormat::Mp4,
    VideoFormat::Mkv,
    VideoFormat::Mov,
    VideoFormat::Webm,
];
/// Sizes offered, by the longer and shorter side of the largest picture. A
/// picture that stands gets them standing.
pub const SIZES: [((u32, u32), &str); 5] = [
    ((3840, 2160), "4K UHD (3840×2160)"),
    ((2560, 1440), "2K QHD (2560×1440)"),
    ((1920, 1080), "Full HD (1920×1080)"),
    ((1280, 720), "HD (1280×720)"),
    ((854, 480), "SD (854×480)"),
];
/// Qualities in the order they are offered; the first is the usual one.
pub const QUALITIES: [(Quality, &str); 6] = [
    (Quality::Medium, "default"),
    (Quality::Highest, "veryhigh"),
    (Quality::High, "high"),
    (Quality::Low, "low"),
    (Quality::Lower, "verylow"),
    (Quality::Lowest, "superlow"),
];
/// Speeds in the order they are offered; the first is the usual one.
pub const SPEEDS: [(Speed, &str); 4] = [
    (Speed::Fast, "default"),
    (Speed::Medium, "medium"),
    (Speed::Slow, "slow"),
    (Speed::Slowest, "veryslow"),
];
/// Sound codecs in the order they are offered.
pub const SOUND_CODECS: [(SoundCodec, &str); 3] = [
    (SoundCodec::Aac, "aac"),
    (SoundCodec::Opus, "opus"),
    (SoundCodec::Ac3, "ac3"),
];
/// The formats of [`FORMATS`] as presets name them.
const FORMAT_NAMES: [(VideoFormat, &str); 4] = [
    (VideoFormat::Mp4, "mp4"),
    (VideoFormat::Mkv, "mkv"),
    (VideoFormat::Mov, "mov"),
    (VideoFormat::Webm, "webm"),
];
const SOUND_USES: [(SoundUse, &str); 3] = [
    (SoundUse::Copied, "copy"),
    (SoundUse::Encoded, "reencode"),
    (SoundUse::None, "none"),
];
const SUBTITLES: [(Subtitles, &str); 3] = [
    (Subtitles::Beside, "extract"),
    (Subtitles::Inside, "embedded"),
    (Subtitles::None, "none"),
];
/// Ways to fit in a size in the order they are offered; the first is the usual
/// one.
pub const FITTINGS: [(Fitting, &str); 3] = [
    (Fitting::Automatic, "auto"),
    (Fitting::Detail, "keep_resolution"),
    (Fitting::Files, "split"),
];
const MAKERS: [(CardMaker, &str); 3] = [
    (CardMaker::Nvidia, "nvidia"),
    (CardMaker::Amd, "amd"),
    (CardMaker::Intel, "intel"),
];
/// In kbit/s, as offered for each sound track.
pub const SOUND_BITRATES: [u32; 5] = [96, 128, 192, 256, 320];
/// Whole frames per second, as offered.
pub const RATES: [u32; 6] = [60, 50, 30, 25, 24, 15];

/// A place videos are sent to, which takes files up to a size.
#[derive(Debug, PartialEq, Eq)]
pub struct Target {
    /// Its name in the file.
    pub key: &'static str,
    /// The largest file it takes.
    pub bytes: u64,
}

/// The places offered. A megabyte is a million bytes, which is on the safe side
/// of every service.
pub const TARGETS: [Target; 7] = [
    Target {
        key: "whatsapp",
        bytes: 64_000_000,
    },
    Target {
        key: "discord",
        bytes: 20_000_000,
    },
    // Gmail counts 25 MB with the message.
    Target {
        key: "email",
        bytes: 23_000_000,
    },
    Target {
        key: "100mb",
        bytes: 100_000_000,
    },
    Target {
        key: "telegram",
        bytes: 2_000_000_000,
    },
    Target {
        key: "telegram-premium",
        bytes: 4_000_000_000,
    },
    // The largest file FAT32 can hold.
    Target {
        key: "fat32",
        bytes: 4 * 1024 * 1024 * 1024 - 1,
    },
];

/// The largest a new video may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "&'static str")]
pub enum Limit {
    /// As the quality makes it.
    None,
    /// What a place takes.
    Place(&'static Target),
    /// [`Choices::custom_megabytes`].
    Custom,
}

/// As files name it.
impl From<Limit> for &'static str {
    fn from(limit: Limit) -> Self {
        match limit {
            Limit::None => "",
            Limit::Place(target) => target.key,
            Limit::Custom => "custom",
        }
    }
}

impl From<String> for Limit {
    fn from(name: String) -> Self {
        limit(&name)
    }
}

/// A change to the sound that is off or on, with how strong it is even while
/// off.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Strength<T> {
    /// It is applied.
    pub is_on: bool,
    /// How strong it is, or was.
    pub value: T,
}

impl<T: Copy> Strength<T> {
    /// How strong it is, when it is on.
    pub fn applied(self) -> Option<T> {
        self.is_on.then_some(self.value)
    }
}

/// What becomes of the sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundUse {
    /// Copied, without the changes to it.
    Copied,
    /// Encoded again, with the changes to it.
    Encoded,
    /// Left out.
    None,
}

/// The usual ways to encode a video.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Copied as it is.
    FastCopy,
    /// H.264.
    Universal,
    /// H.265.
    Efficient,
    /// AV1.
    Smallest,
}

/// Every mode in the order they are offered, and the codec it encodes to.
pub const MODES: [(Mode, Option<PictureCodec>); 4] = [
    (Mode::FastCopy, None),
    (Mode::Universal, Some(PictureCodec::H264)),
    (Mode::Efficient, Some(PictureCodec::Hevc)),
    (Mode::Smallest, Some(PictureCodec::Av1)),
];

/// Every choice that outlives the window.
#[derive(Debug, Clone, PartialEq)]
pub struct Choices {
    /// `None` saves beside each source.
    pub folder: Option<PathBuf>,
    pub removes_originals: bool,
    /// Removing a file deletes it, without the Trash.
    pub skips_trash: bool,
    /// The window says what it is for when it opens with nothing to do.
    pub greets: bool,
    pub format: VideoFormat,
    /// `None` copies the picture.
    pub codec: Option<PictureCodec>,
    pub is_large_in_hevc: bool,
    pub quality: Quality,
    pub speed: Speed,
    /// Width and height of the box the picture has to fit in.
    pub size: Option<(u32, u32)>,
    pub rate: Option<FrameRate>,
    pub encoder: Encoder,
    /// The processor decodes, whatever encodes.
    pub is_decoded_apart: bool,
    pub sound: SoundUse,
    pub sound_codec: SoundCodec,
    /// In kbit/s for each track.
    pub sound_bitrate: Option<u32>,
    pub channels: Option<Channels>,
    pub subtitles: Subtitles,
    /// The subtitles become files, and nothing else is made.
    pub only_subtitles: bool,
    pub limit: Limit,
    /// From 1 to a million.
    pub custom_megabytes: f64,
    pub fitting: Fitting,
    pub noise_model: NoiseModel,
    /// From 0 to 1.
    pub noise: Strength<f64>,
    /// From 1 to 5; only with [`Self::noise`].
    pub voice_only: Strength<u8>,
    /// From 0 to 1.
    pub gate: Strength<f64>,
    /// From 0 to 1.
    pub compressor: Strength<f64>,
    /// In Hz.
    pub low_cut: Strength<f64>,
    /// In dB.
    pub equalizer: Strength<[f64; EQ_BAND_COUNT]>,
    pub standard_volume: bool,
    /// More for FFmpeg.
    pub options: FfmpegOptions,
    /// The preset in use, until the picture is chosen to be another. What it
    /// has for FFmpeg goes before [`Self::options`].
    pub preset: Option<Rc<Listed>>,
    pub window_size: (i32, i32),
    pub is_maximized: bool,
}

impl Default for Choices {
    fn default() -> Self {
        Self::read(&Values::new(), &[])
    }
}

/// The entry of `names` with this name, or its first.
fn named<T: Clone, const COUNT: usize>(names: &[(T, &str); COUNT], name: &str) -> T {
    let found = names.iter().find(|(_, other)| *other == name);
    found.unwrap_or(&names[0]).0.clone()
}

fn name_of<T: PartialEq>(names: &[(T, &'static str)], value: &T) -> &'static str {
    let found = names.iter().find(|(other, _)| other == value);
    found.map_or("", |(_, name)| name)
}

/// A speed by its name in the file.
fn speed(name: &str) -> Speed {
    match name {
        // These encoded as the usual one or quicker, which it is now.
        "ultrafast" | "veryfast" | "faster" => SPEEDS[0].0,
        name => named(&SPEEDS, name),
    }
}

/// The limit that is the largest file of a place, or a size of one's own, by
/// its name in the file.
fn limit(name: &str) -> Limit {
    if name == "custom" {
        return Limit::Custom;
    }
    let found = TARGETS.iter().find(|target| target.key == name);
    found.map_or(Limit::None, Limit::Place)
}

fn channels(count: u32) -> Option<Channels> {
    match count {
        1 => Some(Channels::Mono),
        2 => Some(Channels::Stereo),
        _ => None,
    }
}

/// What encodes, as the file names it: the maker of a card and its place among
/// all `cards`.
fn encoder(name: &str, place: usize, cards: &[VideoCard]) -> Encoder {
    if name == "software" {
        return Encoder::Processor;
    }
    let Some((maker, _)) = MAKERS.iter().find(|(_, other)| *other == name) else {
        return Encoder::Automatic;
    };
    let is_its = |card: &&VideoCard| card.maker == *maker;
    let card = cards.get(place).filter(is_its);
    match card.or_else(|| cards.iter().find(is_its)) {
        Some(card) => Encoder::Card(card.node.clone()),
        None => Encoder::Automatic,
    }
}

/// The size `text` names, such as `1280x720`, when a picture can have it.
#[must_use]
pub fn parse_size(text: &str) -> Option<(u32, u32)> {
    let (width, height) = text.trim().split_once(['x', 'X', '×'])?;
    let side = |text: &str| {
        let side = text.trim().parse().ok()?;
        (16..=16_384).contains(&side).then_some(side)
    };
    Some((side(width)?, side(height)?))
}

/// The frames per second in `text`, such as `23.976`, or the fraction of them
/// the file has.
#[must_use]
pub fn parse_rate(text: &str) -> Option<FrameRate> {
    let Some((frames, seconds)) = text.split_once('/') else {
        return FrameRate::from_decimal(text.trim().replace(',', ".").parse().ok()?);
    };
    let rate = FrameRate {
        frames: frames.parse().ok()?,
        seconds: seconds.parse().ok()?,
    };
    (1.0..=240.0).contains(&rate.per_second()).then_some(rate)
}

impl Choices {
    /// The choices in `values`, the first ones where there are none, without
    /// the preset in use. `cards` are those of this computer.
    #[must_use]
    pub fn read(values: &Values, cards: &[VideoCard]) -> Self {
        let number = |key, range| settings_file::number(values, key, range);
        let is_on = |key| settings_file::is_on(values, key, false);
        let saved = |key| settings_file::text(values, key);
        let strength = |key, value, range, usual| Strength {
            is_on: is_on(key),
            value: number(value, range).unwrap_or(usual),
        };
        let size =
            |key, least, default| number(key, least..=32_768.0).map_or(default, |size| size as i32);

        let codec = match saved("video-codec") {
            "copy" => None,
            _ if is_on("force-copy-video") => None,
            name => Some(named(&CODECS, name)),
        };
        let model = number("noise-model", 0.0..=1.0).unwrap_or(0.0) as usize;
        let (noise_model, full) = NOISE_MODELS[model];
        let noise = strength(
            "noise-reduction",
            "noise-reduction-strength",
            0.0..=1.0,
            1.0,
        );
        let folder = PathBuf::from(saved("output-folder"));
        let is_elsewhere = is_on("use-custom-output-folder") && folder.is_absolute();
        let index = number("output-format-index", 0.0..=3.0).unwrap_or(0.0) as usize;
        let mut choices = Self {
            folder: is_elsewhere.then_some(folder),
            removes_originals: is_on("delete-original"),
            skips_trash: is_on("skip-trash"),
            greets: settings_file::is_on(values, "show-welcome-dialog", true),
            format: FORMATS[index],
            codec,
            is_large_in_hevc: is_on("uhd-h265"),
            quality: named(&QUALITIES, saved("video-quality")),
            speed: speed(saved("preset")),
            size: parse_size(saved("video-resolution")),
            rate: parse_rate(saved("video-fps")),
            encoder: encoder(
                saved("gpu"),
                number("gpu-device-index", 0.0..=255.0).unwrap_or(0.0) as usize,
                cards,
            ),
            is_decoded_apart: is_on("gpu-partial"),
            sound: named(&SOUND_USES, saved("audio-handling")),
            sound_codec: named(&SOUND_CODECS, saved("audio-codec")),
            sound_bitrate: saved("audio-bitrate")
                .trim_end_matches('k')
                .parse()
                .ok()
                .filter(|bitrate| (8..=1536).contains(bitrate)),
            channels: saved("audio-channels").parse().ok().and_then(channels),
            subtitles: match saved("subtitle-extract") {
                "" => Subtitles::Inside,
                name => named(&SUBTITLES, name),
            },
            only_subtitles: is_on("only-extract-subtitles"),
            limit: limit(saved("size-target")),
            custom_megabytes: number("size-target-mb", 1.0..=1_000_000.0).unwrap_or(50.0),
            fitting: named(&FITTINGS, saved("size-strategy")),
            noise_model,
            noise: Strength {
                value: noise_model.strength(noise.value * full),
                ..noise
            },
            voice_only: Strength {
                is_on: is_on("voice-only"),
                value: number("voice-only-sensitivity", 1.0..=5.0).unwrap_or(3.0) as u8,
            },
            gate: strength("noise-gate-enabled", "noise-gate-intensity", 0.0..=1.0, 0.5),
            compressor: strength("compressor-enabled", "compressor-intensity", 0.0..=1.0, 1.0),
            low_cut: strength("hpf-enabled", "hpf-frequency", 20.0..=500.0, 80.0),
            equalizer: Strength {
                is_on: is_on("eq-enabled"),
                value: settings_file::gains(values, "eq-bands", MOST_GAIN).unwrap_or_default(),
            },
            standard_volume: is_on("normalize-enabled"),
            options: FfmpegOptions::parse(saved(OPTIONS)).unwrap_or_default(),
            preset: None,
            window_size: (
                size("window-width", 320.0, 1100),
                size("window-height", 240.0, 720),
            ),
            is_maximized: is_on("window-maximized"),
        };
        choices.set_format(choices.format);
        choices
    }

    /// Put them in `values`. `cards` are those of this computer.
    pub fn write(&self, values: &mut Values, cards: &[VideoCard]) {
        let folder = self.folder.as_deref().map(Path::to_string_lossy);
        let size = self.size.map(|(width, height)| format!("{width}x{height}"));
        let rate = self.rate.map(|rate| match rate.seconds {
            1 => rate.frames.to_string(),
            seconds => format!("{}/{seconds}", rate.frames),
        });
        let format = FORMATS.iter().position(|format| *format == self.format);
        let place = match &self.encoder {
            Encoder::Card(node) => cards.iter().position(|card| card.node == *node),
            Encoder::Automatic | Encoder::Processor => None,
        };
        let gpu = match place {
            _ if self.encoder == Encoder::Processor => "software",
            Some(place) => name_of(&MAKERS, &cards[place].maker),
            None => "auto",
        };
        let bitrate = self.sound_bitrate.map(|bitrate| format!("{bitrate}k"));
        let channels = self.channels.map(|channels| (channels as u32).to_string());
        let preset = self.preset.as_ref().map(|preset| preset.id.clone());
        let model = NOISE_MODELS
            .iter()
            .position(|(model, _)| *model == self.noise_model)
            .unwrap_or(0);
        let noise = self.noise_model.attenuation_db(self.noise.value) / NOISE_MODELS[model].1;
        let gains = self.equalizer.value.map(|gain| gain.to_string());
        for (key, value) in [
            ("use-custom-output-folder", self.folder.is_some().into()),
            ("delete-original", self.removes_originals.into()),
            ("skip-trash", self.skips_trash.into()),
            ("show-welcome-dialog", self.greets.into()),
            ("output-format-index", format.unwrap_or(0).into()),
            (
                "video-codec",
                self.codec
                    .map_or("copy", |codec| name_of(&CODECS, &codec))
                    .into(),
            ),
            ("force-copy-video", self.codec.is_none().into()),
            ("uhd-h265", self.is_large_in_hevc.into()),
            ("video-quality", name_of(&QUALITIES, &self.quality).into()),
            ("preset", name_of(&SPEEDS, &self.speed).into()),
            ("video-resolution", size.unwrap_or_default().into()),
            ("video-fps", rate.unwrap_or_default().into()),
            ("gpu", gpu.into()),
            ("gpu-device-index", place.unwrap_or(0).into()),
            ("gpu-partial", self.is_decoded_apart.into()),
            ("audio-handling", name_of(&SOUND_USES, &self.sound).into()),
            (
                "audio-codec",
                name_of(&SOUND_CODECS, &self.sound_codec).into(),
            ),
            ("audio-bitrate", bitrate.unwrap_or_default().into()),
            ("audio-channels", channels.unwrap_or_default().into()),
            (
                "subtitle-extract",
                name_of(&SUBTITLES, &self.subtitles).into(),
            ),
            ("only-extract-subtitles", self.only_subtitles.into()),
            ("size-target", <&str>::from(self.limit).into()),
            ("size-target-mb", self.custom_megabytes.into()),
            ("size-strategy", name_of(&FITTINGS, &self.fitting).into()),
            ("noise-reduction", self.noise.is_on.into()),
            ("noise-reduction-strength", noise.into()),
            ("noise-model", model.into()),
            ("voice-only", self.voice_only.is_on.into()),
            ("voice-only-sensitivity", self.voice_only.value.into()),
            ("noise-gate-enabled", self.gate.is_on.into()),
            ("noise-gate-intensity", self.gate.value.into()),
            ("compressor-enabled", self.compressor.is_on.into()),
            ("compressor-intensity", self.compressor.value.into()),
            ("hpf-enabled", self.low_cut.is_on.into()),
            ("hpf-frequency", self.low_cut.value.into()),
            ("eq-enabled", self.equalizer.is_on.into()),
            ("eq-bands", gains.join(",").into()),
            ("normalize-enabled", self.standard_volume.into()),
            (OPTIONS, self.options.to_string().into()),
            (PRESET, preset.unwrap_or_default().into()),
            ("window-width", self.window_size.0.into()),
            ("window-height", self.window_size.1.into()),
            ("window-maximized", self.is_maximized.into()),
        ] {
            values.insert(key.to_owned(), value);
        }
        // The last folder stays, to be offered again.
        if let Some(folder) = folder {
            values.insert("output-folder".to_owned(), folder.into());
        }
    }

    /// The usual way these choices are, when they are one and no preset's.
    #[must_use]
    pub fn mode(&self) -> Option<Mode> {
        if self.preset.is_some() {
            return None;
        }
        let (mode, _) = MODES.iter().find(|(_, codec)| *codec == self.codec)?;
        (*mode == Mode::FastCopy || self.quality == QUALITIES[0].0).then_some(*mode)
    }

    /// Encode the picture in the way `mode` does.
    pub fn set_mode(&mut self, mode: Mode) {
        if let Some((_, codec)) = MODES.iter().find(|(other, _)| *other == mode) {
            self.set_codec(*codec);
        }
        if mode != Mode::FastCopy {
            self.quality = QUALITIES[0].0;
        }
        self.preset = None;
    }

    /// Encode the picture with this `quality`.
    pub fn set_quality(&mut self, quality: Quality) {
        if self.quality != quality {
            self.quality = quality;
            self.preset = None;
        }
    }

    /// Choose what the preset `used` says, and leave the rest. `cards` are those
    /// of this computer.
    pub fn use_preset(&mut self, used: Rc<Listed>, cards: &[VideoCard]) {
        let preset = &used.preset;
        let (video, audio) = (&preset.video, &preset.audio);
        let is_copy = video.codec.as_deref() == Some("copy");
        self.size = video.resolution.as_deref().and_then(parse_size);
        self.rate = preset.rate();
        if is_copy {
            (self.size, self.rate) = (None, None);
        }
        if let Some(name) = &video.quality {
            self.quality = named(&QUALITIES, name);
        }
        if let Some(name) = &video.speed {
            self.speed = speed(name);
        }
        if let Some(name) = &video.gpu {
            self.encoder = encoder(name, 0, cards);
        }
        if let Some(name) = &audio.mode {
            self.sound = named(&SOUND_USES, name);
        }
        if let Some(name) = &audio.codec {
            self.sound_codec = named(&SOUND_CODECS, name);
        }
        if let Some(count) = audio.channels {
            self.channels = channels(count);
        }
        self.sound_bitrate = preset.kilobits().or(self.sound_bitrate);
        self.standard_volume = audio.normalize.unwrap_or(self.standard_volume);
        if let Some(name) = preset.subtitles() {
            self.subtitles = named(&SUBTITLES, name);
        }
        self.limit = preset.target().map_or(Limit::None, limit);
        self.set_format(
            preset
                .format()
                .map_or(self.format, |name| named(&FORMAT_NAMES, name)),
        );
        // Last, for a format that does not take it gives way.
        if let Some(name) = &video.codec {
            self.set_codec((!is_copy).then(|| named(&CODECS, name)));
        }
        self.preset = Some(used);
    }

    /// Encode the picture to `codec`, or copy it, in a format that takes it.
    pub fn set_codec(&mut self, codec: Option<PictureCodec>) {
        if self.codec == codec {
            return;
        }
        self.codec = codec;
        self.preset = None;
        if let Some(codec) = codec
            && !self.format.takes(codec)
        {
            self.set_format(if codec == PictureCodec::ProRes {
                VideoFormat::Mov
            } else {
                VideoFormat::Mp4
            });
        }
    }

    /// Write files of the kind `format`, with codecs that it takes.
    pub fn set_format(&mut self, format: VideoFormat) {
        self.format = format;
        if !format.takes_sound(self.sound_codec) {
            self.sound_codec = SOUND_CODECS
                .iter()
                .map(|(codec, _)| *codec)
                .find(|codec| format.takes_sound(*codec))
                .unwrap_or(SOUND_CODECS[0].0);
        }
        if self.codec.is_some_and(|codec| !format.takes(codec)) {
            self.codec = CODECS
                .iter()
                .map(|(codec, _)| *codec)
                .find(|codec| format.takes(*codec));
            self.preset = None;
        }
    }

    /// What becomes of the subtitles.
    #[must_use]
    pub fn made_of_subtitles(&self) -> Subtitles {
        if self.only_subtitles {
            Subtitles::Alone
        } else {
            self.subtitles
        }
    }

    /// The largest file wanted, in bytes.
    #[must_use]
    pub fn most_bytes(&self) -> Option<u64> {
        match self.limit {
            Limit::None => None,
            Limit::Place(target) => Some(target.bytes),
            Limit::Custom => Some((self.custom_megabytes * 1e6) as u64),
        }
    }

    /// The changes to the sound, which a copy of it takes none of.
    #[must_use]
    pub fn effects(&self) -> Effects {
        if self.sound != SoundUse::Encoded {
            return Effects::NONE;
        }
        Effects {
            low_cut: self.low_cut.applied(),
            compressor: self.compressor.applied(),
            noise: self.noise.applied().map(|strength| Noise {
                model: self.noise_model,
                strength,
                voice_only: self.voice_only.applied(),
            }),
            gate: self.gate.applied(),
            equalizer: self.equalizer.applied().unwrap_or_default(),
            standard_volume: self.standard_volume,
            ..Effects::NONE
        }
    }

    /// How each new file is written. `is_forced` encodes a picture that already
    /// is as wanted, too.
    #[must_use]
    pub fn output(&self, is_forced: bool) -> VideoOutput {
        let picture = match self.codec {
            None => Picture::Kept,
            Some(codec) => Picture::Encoded(PictureEncoding {
                codec,
                is_large_in_hevc: self.is_large_in_hevc,
                is_forced: is_forced || self.quality != QUALITIES[0].0,
                quality: self.quality,
                speed: self.speed,
                fit: self
                    .size
                    .map(|(width, height)| (width.max(height), width.min(height))),
                rate: self.rate,
            }),
        };
        let mut output = VideoOutput {
            format: self.format,
            picture,
            encoder: self.encoder.clone(),
            is_decoded_apart: self.is_decoded_apart,
            sound: match self.sound {
                SoundUse::Copied => Sound::Kept,
                SoundUse::None => Sound::None,
                SoundUse::Encoded => Sound::Encoded(SoundEncoding {
                    codec: self.sound_codec,
                    bitrate: self.sound_bitrate,
                    channels: self.channels,
                }),
            },
            effects: self.effects(),
            subtitles: self.made_of_subtitles(),
            marked: Cuts {
                used_for: CutUse::Together,
                in_marked_order: false,
            },
            folder: self.folder.clone(),
            limit: self.most_bytes().map(|bytes| SizeLimit {
                bytes,
                fitting: self.fitting,
            }),
            options: self.options.clone(),
            encoder_options: BTreeMap::new(),
        };
        if let Some(used) = &self.preset {
            used.preset.add_to(&mut output);
        }
        output
    }

    /// What becomes of a source once all of it is converted.
    #[must_use]
    pub fn originals(&self) -> Originals {
        match (self.removes_originals, self.skips_trash) {
            (false, _) => Originals::Keep,
            (true, false) => Originals::Trash,
            (true, true) => Originals::Delete,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn cards() -> [VideoCard; 2] {
        let card = |node: &str, maker| VideoCard {
            node: node.into(),
            maker,
        };
        [
            card("/dev/dri/renderD128", CardMaker::Intel),
            card("/dev/dri/renderD129", CardMaker::Nvidia),
        ]
    }

    fn read(values: serde_json::Value) -> Choices {
        Choices::read(values.as_object().unwrap(), &cards())
    }

    /// The first values are those of the program before this one.
    #[test]
    fn a_new_file_converts_to_h264() {
        let choices = Choices::default();
        assert_eq!(choices.mode(), Some(Mode::Universal));
        assert_eq!(choices.format, VideoFormat::Mp4);
        let output = choices.output(false);
        assert_eq!(output.sound, Sound::Kept);
        assert_eq!(output.subtitles, Subtitles::Inside);
        assert_eq!(output.encoder, Encoder::Automatic);
        assert_eq!((output.limit, output.folder), (None, None));
        assert_eq!(choices.originals(), Originals::Keep);
    }

    /// Values written by the program before this one.
    #[test]
    fn the_file_of_the_other_program_is_understood() {
        let choices = read(json!({
            "output-folder": "/media/x", "use-custom-output-folder": true,
            "gpu": "nvidia", "gpu-device-index": 1, "video-codec": "h265",
            "video-quality": "medium", "preset": "veryfast", "video-resolution": "1080x1920",
            "video-fps": "24", "output-format-index": 1, "audio-handling": "reencode",
            "audio-codec": "opus", "audio-bitrate": "192k", "audio-channels": "2",
            "subtitle-extract": "extract", "size-target": "whatsapp",
            "size-strategy": "split", "noise-reduction": true, "noise-reduction-strength": 1.0,
            "noise-model": 1, "eq-enabled": true, "eq-bands": "0,0,0,1.0,0,1,2,3,1,-40"
        }));
        assert_eq!(choices.mode(), Some(Mode::Efficient));
        let output = choices.output(false);
        assert_eq!(output.folder.as_deref(), Some(Path::new("/media/x")));
        assert_eq!(output.encoder, Encoder::Card("/dev/dri/renderD129".into()));
        assert_eq!(output.format, VideoFormat::Mkv);
        let Picture::Encoded(encoding) = output.picture else {
            panic!("a copy");
        };
        assert_eq!(encoding.fit, Some((1920, 1080)));
        assert_eq!(
            (encoding.quality, encoding.speed),
            (Quality::Medium, Speed::Fast)
        );
        assert!(!encoding.is_forced);
        let sound = SoundEncoding {
            codec: SoundCodec::Opus,
            bitrate: Some(192),
            channels: Some(Channels::Stereo),
        };
        assert_eq!(output.sound, Sound::Encoded(sound));
        assert_eq!(output.subtitles, Subtitles::Beside);
        let limit = output.limit.unwrap();
        assert_eq!((limit.bytes, limit.fitting), (64_000_000, Fitting::Files));
        let noise = output.effects.noise.unwrap();
        assert_eq!(noise.model, NoiseModel::DpdfNet2);
        let attenuation = noise.model.attenuation_db(noise.strength);
        assert!((attenuation - 48.0).abs() < 1e-6, "{attenuation}");
        let gains = output.effects.equalizer;
        assert_eq!(gains, [0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 2.0, 3.0, 1.0, -12.0]);
    }

    #[test]
    fn values_out_of_place_are_the_usual_ones() {
        let choices = read(json!({
            "gpu": "amd", "gpu-device-index": 7, "video-codec": 3, "video-quality": "x",
            "preset": [], "video-resolution": "0x99999", "video-fps": "1000",
            "output-format-index": 9, "audio-bitrate": "-5k", "size-target": "nowhere",
            "size-target-mb": 1e99, "noise-model": -1, "hpf-frequency": 9000,
            "use-custom-output-folder": true, "output-folder": "relative",
            "voice-only-sensitivity": 77, "window-width": 1e12, "additional-options": "-i x"
        }));
        assert_eq!(choices, Choices::default());
    }

    #[test]
    fn choices_come_back_as_they_were_saved() {
        let mut changed = Choices::default();
        changed.set_codec(None);
        changed.folder = Some("/media/pen drive".into());
        changed.encoder = Encoder::Card("/dev/dri/renderD129".into());
        changed.noise.is_on = true;
        changed.voice_only.value = 5;
        changed.limit = Limit::Custom;
        changed.custom_megabytes = 12.5;
        changed.equalizer.value[2] = -3.5;
        let software = Choices {
            encoder: Encoder::Processor,
            size: Some((1280, 720)),
            rate: parse_rate("29.97"),
            sound: SoundUse::Encoded,
            sound_bitrate: Some(128),
            only_subtitles: true,
            limit: Limit::Place(&TARGETS[6]),
            options: FfmpegOptions::parse("-metadata title='My film' -t 30").unwrap(),
            ..Choices::default()
        };
        for choices in [Choices::default(), changed, software] {
            let mut values = Values::new();
            values.insert("of-tomorrow".to_owned(), "x".into());
            choices.write(&mut values, &cards());
            assert_eq!(Choices::read(&values, &cards()), choices);
            assert_eq!(values["of-tomorrow"], "x");
        }
    }

    #[test]
    fn the_folder_outlives_its_use() {
        let mut values = Values::new();
        let mut choices = Choices {
            folder: Some("/media/x".into()),
            ..Choices::default()
        };
        choices.write(&mut values, &[]);
        choices.folder = None;
        choices.write(&mut values, &[]);
        assert_eq!(values["output-folder"], "/media/x");
        assert_eq!(Choices::read(&values, &[]).folder, None);
    }

    #[test]
    fn a_format_and_its_codec_go_together() {
        let mut choices = Choices::default();
        choices.set_format(VideoFormat::Webm);
        assert_eq!(choices.codec, Some(PictureCodec::Av1));
        assert_eq!(choices.sound_codec, SoundCodec::Opus);
        choices.set_codec(Some(PictureCodec::ProRes));
        assert_eq!(choices.format, VideoFormat::Mov);
        choices.set_mode(Mode::Smallest);
        assert_eq!(choices.format, VideoFormat::Mp4);
        choices.set_mode(Mode::FastCopy);
        choices.set_format(VideoFormat::Webm);
        assert_eq!(choices.codec, None, "a copy asks nothing of the format");
    }

    #[test]
    fn copied_sound_takes_no_effect() {
        let mut choices = Choices {
            standard_volume: true,
            ..Choices::default()
        };
        assert_eq!(choices.effects(), Effects::NONE);
        choices.sound = SoundUse::Encoded;
        assert!(choices.effects().standard_volume);
    }
}
