//! What a window asks for: the files, their segments, the format and the
//! effects.

use std::path::PathBuf;

use big_audio_effects::equalizer::EQ_BAND_COUNT;
use big_audio_effects::noise_reduction::NoiseModel;
use serde::{Deserialize, Serialize};

use crate::media::Cut;

/// Everything one press of Convert does.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Job {
    /// The files and tracks, in queue order.
    pub entries: Vec<Entry>,
    /// The file each one becomes.
    pub output: Output,
    /// What changes in the sound.
    pub effects: Effects,
    /// What the marked parts of an entry are for.
    pub cuts: Cuts,
    /// All entries become one file, named and tagged after the first.
    pub join: bool,
    /// What becomes of a file once all of it is converted.
    pub originals: Originals,
}

/// A file, or one audio track of a video.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// Absolute path of the file or video.
    #[serde(with = "crate::paths")]
    pub path: PathBuf,
    /// The track, for a video that is in the queue by its tracks.
    pub track: Option<Track>,
    /// Marked parts, in the order they were marked. Empty converts all of it.
    pub cuts: Vec<Cut>,
}

/// One audio track of a video.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    /// FFmpeg's index of the stream in the file.
    pub stream: u32,
    /// How many audio tracks the video has, in the queue or not.
    pub of: usize,
    /// Name of the output file, without its extension.
    pub name: String,
}

/// The kind of file to write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Format {
    /// MPEG-1/2 Layer III.
    Mp3,
    /// Lossless, compressed.
    Flac,
    /// Vorbis in Ogg.
    Ogg,
    /// PCM in the precision of the source.
    Wav,
    /// AAC in an MPEG-4 file: unlike raw AAC, it takes tags and artwork.
    M4a,
    /// Opus in Ogg.
    Opus,
    /// The encoded sound as it is, in a container that takes it.
    Original,
}

/// Bitrates offered for a lossy format, in kbit/s. Ogg starts at the second.
pub const BITRATES: [u32; 8] = [32, 64, 96, 128, 160, 192, 256, 320];

/// Channels of the output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Channels {
    /// One channel.
    Mono = 1,
    /// Two channels.
    Stereo = 2,
}

/// How the output files are written.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Output {
    /// The kind of file.
    pub format: Format,
    /// One of [`BITRATES`]; `None` leaves it to the encoder.
    pub bitrate: Option<u32>,
    /// `bitrate` is for stereo: mono takes half, 5.1 three times as much.
    pub bitrate_follows_channels: bool,
    /// `None` keeps the source's.
    pub channels: Option<Channels>,
    /// In Hz; `None` keeps the source's, or the nearest the format has.
    pub sample_rate: Option<u32>,
    /// Floating-point sound may become 24-bit FLAC.
    pub allow_precision_loss: bool,
    /// An existing folder; `None` writes beside each source.
    #[serde(with = "crate::paths::optional")]
    pub folder: Option<PathBuf>,
}

/// Changes to the sound, in the order they are applied.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Effects {
    /// Take out what is lower than this, from 20 to 500 Hz: wind, a hum.
    pub low_cut: Option<f64>,
    /// Lift quiet parts, by 0 to 1.
    pub compressor: Option<f64>,
    /// Clean the voice.
    pub noise: Option<Noise>,
    /// Silence the pauses, by 0 to 1: the higher, the louder what still counts
    /// as one.
    pub gate: Option<f64>,
    /// Level in dB wanted at each band of `big_audio_effects::equalizer`.
    pub equalizer: [f64; EQ_BAND_COUNT],
    /// 1 leaves the volume as it is.
    pub volume: f64,
    /// 1 is the speed of the source.
    pub speed: f64,
    /// Bring the whole file to -16 LUFS.
    pub standard_volume: bool,
}

impl Effects {
    /// No change at all.
    pub const NONE: Self = Self {
        low_cut: None,
        compressor: None,
        noise: None,
        gate: None,
        equalizer: [0.0; EQ_BAND_COUNT],
        volume: 1.0,
        speed: 1.0,
        standard_volume: false,
    };
}

/// Noise reduction.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Noise {
    /// The model that cleans.
    pub model: NoiseModel,
    /// From 0 to 1, as [`NoiseModel::attenuation_db`] takes it.
    pub strength: f64,
    /// Silence what is not a voice, at a sensitivity from 1 to 5.
    pub voice_only: Option<u8>,
}

/// The marked parts of the entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cuts {
    /// What becomes of them.
    pub used_for: CutUse,
    /// Keep the order they were marked in, not the source's.
    pub in_marked_order: bool,
}

/// What the marked parts become.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CutUse {
    /// One file with all of them.
    Together,
    /// A file each.
    Separate,
    /// They leave, and the rest becomes one file.
    Remove,
}

/// What becomes of a source once everything in it is in the outputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Originals {
    /// It stays.
    Keep,
    /// It goes to the Trash.
    Trash,
    /// It is deleted.
    Delete,
}
