//! What the choices for a video are called in the settings file, in presets and
//! on the command line. Each list is in the order a window offers it, and
//! begins with the usual one.

use big_audio_effects::noise_reduction::NoiseModel;

use super::{
    CardMaker, Encoder, FrameRate, PictureCodec, Quality, SoundCodec, Speed, Subtitles, VideoCard,
    VideoFormat,
};
use crate::job::Channels;

/// Picture codecs.
pub const CODECS: [(PictureCodec, &str); 5] = [
    (PictureCodec::H264, "h264"),
    (PictureCodec::Hevc, "h265"),
    (PictureCodec::Av1, "av1"),
    (PictureCodec::Vp9, "vp9"),
    (PictureCodec::ProRes, "prores"),
];
/// Kinds of file, by their extension. The settings file has their place here.
pub const FORMATS: [(VideoFormat, &str); 4] = [
    (VideoFormat::Mp4, "mp4"),
    (VideoFormat::Mkv, "mkv"),
    (VideoFormat::Mov, "mov"),
    (VideoFormat::Webm, "webm"),
];
/// Qualities; [`quality`] knows another name of the usual one.
pub const QUALITIES: [(Quality, &str); 6] = [
    (Quality::Medium, "default"),
    (Quality::Highest, "veryhigh"),
    (Quality::High, "high"),
    (Quality::Low, "low"),
    (Quality::Lower, "verylow"),
    (Quality::Lowest, "superlow"),
];
/// Speeds; [`speed`] knows other names of the usual one.
pub const SPEEDS: [(Speed, &str); 4] = [
    (Speed::Fast, "default"),
    (Speed::Medium, "medium"),
    (Speed::Slow, "slow"),
    (Speed::Slowest, "veryslow"),
];
/// Sound codecs.
pub const SOUND_CODECS: [(SoundCodec, &str); 3] = [
    (SoundCodec::Aac, "aac"),
    (SoundCodec::Opus, "opus"),
    (SoundCodec::Ac3, "ac3"),
];
/// What becomes of the subtitles.
pub const SUBTITLES: [(Subtitles, &str); 3] = [
    (Subtitles::Beside, "extract"),
    (Subtitles::Inside, "embedded"),
    (Subtitles::None, "none"),
];
/// Makers of video cards.
pub const MAKERS: [(CardMaker, &str); 3] = [
    (CardMaker::Nvidia, "nvidia"),
    (CardMaker::Amd, "amd"),
    (CardMaker::Intel, "intel"),
];
/// The noise models by their number, and the attenuation in dB that is all of
/// the strength in the settings file and on the command line.
pub const NOISE_MODELS: [(NoiseModel, f64); 2] = [
    (NoiseModel::DeepFilterNet3, 24.0),
    (NoiseModel::DpdfNet2, 48.0),
];

/// A place videos are sent to, which takes files up to a size.
#[derive(Debug, PartialEq, Eq)]
pub struct Target {
    /// Its name.
    pub key: &'static str,
    /// The largest file it takes.
    pub bytes: u64,
}

/// The places known. A megabyte is a million bytes, which is on the safe side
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

/// What is called `name` in `names`.
#[must_use]
pub fn named<T: Copy>(names: &[(T, &str)], name: &str) -> Option<T> {
    let found = names.iter().find(|(_, other)| *other == name);
    found.map(|(value, _)| *value)
}

/// What `value` is called in `names`, or nothing.
#[must_use]
pub fn name_of<T: PartialEq>(names: &[(T, &'static str)], value: &T) -> &'static str {
    let found = names.iter().find(|(other, _)| other == value);
    found.map_or("", |(_, name)| name)
}

/// The place called `key`.
#[must_use]
pub fn target(key: &str) -> Option<&'static Target> {
    TARGETS.iter().find(|target| target.key == key)
}

/// The quality called `name`.
#[must_use]
pub fn quality(name: &str) -> Option<Quality> {
    match name {
        "medium" => Some(Quality::Medium),
        name => named(&QUALITIES, name),
    }
}

/// The speed called `name`.
#[must_use]
pub fn speed(name: &str) -> Option<Speed> {
    match name {
        // These encoded as the usual one or quicker, which it is now.
        "ultrafast" | "veryfast" | "faster" => Some(Speed::Fast),
        name => named(&SPEEDS, name),
    }
}

/// What encodes: `software`, or the maker of one of `cards`. It is the one at
/// `place` when that is of the maker.
#[must_use]
pub fn encoder(name: &str, place: usize, cards: &[VideoCard]) -> Encoder {
    if name == "software" {
        return Encoder::Processor;
    }
    let Some(maker) = named(&MAKERS, name) else {
        return Encoder::Automatic;
    };
    let is_its = |card: &&VideoCard| card.maker == maker;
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

/// The frames per second in `text`, such as `23.976` or `24000/1001`.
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

/// The kilobits per second in `text`, such as `192k`, when a sound can have
/// them.
#[must_use]
pub fn parse_kilobits(text: &str) -> Option<u32> {
    let digits = text.trim_end_matches(['k', 'K', 'm', 'M']);
    let number: u32 = digits.parse().ok()?;
    let kilobits = match &text[digits.len()..] {
        "" => number / 1000,
        "k" | "K" => number,
        "m" | "M" => number.checked_mul(1000)?,
        _ => return None,
    };
    (8..=1536).contains(&kilobits).then_some(kilobits)
}

/// The channels that `count` of them are.
#[must_use]
pub fn channels(count: u32) -> Option<Channels> {
    match count {
        1 => Some(Channels::Mono),
        2 => Some(Channels::Stereo),
        _ => None,
    }
}
