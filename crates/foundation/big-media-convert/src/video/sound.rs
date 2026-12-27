//! The sound tracks of a video: how each is encoded, and those that change
//! before they go into the file.

use std::path::{Path, PathBuf};

use super::source::VideoSource;
use super::streams::{SoundAs, Streams};
use super::{FfmpegOptions, SoundCodec, SoundEncoding};
use crate::encoding::{Encoding, FLAC_BLOCK, OPUS_LAYOUTS};
use crate::error::Result;
use crate::filters::Chain;
use crate::media::{Cut, Stream};
use crate::process::{Cancel, Tell};
use crate::render::{Piece, Render, State};

/// Seconds no video lasts.
const LONGEST: f64 = 1e6;

impl SoundCodec {
    /// As ffprobe calls it.
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Aac => "aac",
            Self::Opus => "opus",
            Self::Ac3 => "ac3",
        }
    }

    fn encoder(self) -> &'static str {
        match self {
            Self::Opus => "libopus",
            Self::Aac | Self::Ac3 => self.name(),
        }
    }
}

impl SoundEncoding {
    /// In kbit/s, for a track that has `channels`.
    fn bitrate_of(self, channels: u32) -> u32 {
        let channels = self.channels.map_or(channels, |chosen| chosen as u32);
        self.bitrate.unwrap_or(match (self.codec, channels) {
            (SoundCodec::Aac, _) => 64 * channels,
            (SoundCodec::Opus, _) => 48 * channels,
            (SoundCodec::Ac3, 0..=2) => 96 * channels,
            (SoundCodec::Ac3, _) => 448,
        })
    }
}

impl SoundAs {
    /// About how many bits each second of `stream` takes in it.
    pub(super) fn bits(self, stream: &Stream) -> f64 {
        let channels = f64::from(stream.channels);
        match self {
            Self::Copy => stream.bitrate.unwrap_or(64_000.0 * channels),
            Self::Lossless(_) => 10.0 * f64::from(stream.rate) * channels,
            Self::Encoded(encoding) => 1000.0 * f64::from(encoding.bitrate_of(stream.channels)),
        }
    }

    fn codec(self) -> &'static str {
        match self {
            Self::Copy => "copy",
            Self::Lossless(codec) => codec,
            Self::Encoded(encoding) => encoding.codec.encoder(),
        }
    }

    /// The channel layouts the encoder takes, where it is particular.
    fn layouts(self, channels: u32) -> Option<&'static str> {
        let Self::Encoded(encoding) = self else {
            return None;
        };
        let is_kept = encoding.channels.is_none() && channels > 2;
        (is_kept && encoding.codec == SoundCodec::Opus).then_some(OPUS_LAYOUTS)
    }

    /// FFmpeg's options for the sound track `number` of a file, which had
    /// `channels`.
    pub(super) fn options(self, number: usize, channels: u32) -> Vec<String> {
        let mut options = vec![format!("-c:a:{number}"), self.codec().to_owned()];
        if let Self::Encoded(encoding) = self {
            options.push(format!("-b:a:{number}"));
            options.push(format!("{}k", encoding.bitrate_of(channels)));
            if let Some(chosen) = encoding.channels {
                options.push(format!("-ac:a:{number}"));
                options.push((chosen as u32).to_string());
            }
        }
        options
    }

    /// [`Self::options`] where no other filter runs before the encoder.
    pub(super) fn options_alone(self, number: usize, channels: u32) -> Vec<String> {
        let mut options = self.options(number, channels);
        if let Some(layouts) = self.layouts(channels) {
            options.push(format!("-filter:a:{number}"));
            options.push(format!("aformat=channel_layouts={layouts}"));
        }
        options
    }

    /// A file with the sound alone, for a track that has `channels`.
    fn alone(self, channels: u32) -> Encoding {
        let muxer = if self.codec().starts_with("pcm_") {
            "mov"
        } else {
            "mp4"
        };
        let mut arguments = vec!["-f".to_owned(), muxer.to_owned()];
        arguments.extend(self.options(0, channels));
        if self == Self::Lossless("flac") {
            arguments.extend(FLAC_BLOCK.map(str::to_owned));
        }
        let chosen = match self {
            Self::Encoded(encoding) => encoding.channels,
            Self::Copy | Self::Lossless(_) => None,
        };
        Encoding {
            extension: muxer,
            arguments,
            is_copy: false,
            rate: None,
            channels: chosen.map(|channels| channels as u32),
            bits: None,
            layouts: self.layouts(channels),
        }
    }
}

/// The sounds of a video with their effects, and only the parts wanted.
pub(super) struct Changed<'a> {
    pub(super) source: &'a VideoSource,
    pub(super) streams: &'a Streams<'a>,
    /// Empty for all of it.
    pub(super) parts: &'a [Cut],
    pub(super) chain: &'a Chain,
    pub(super) options: &'a FfmpegOptions,
    pub(super) standard_volume: bool,
    /// Seconds after its own time at which the sound is wanted.
    pub(super) delay: f64,
    pub(super) cancel: &'a Cancel,
    /// Told the fraction done.
    pub(super) tell: Tell<'a>,
}

impl Changed<'_> {
    /// Write each sound that is not copied to a file of its own in `folder`, as
    /// long as the picture and in time with it. Also tells whether all of it
    /// was read.
    pub(super) fn write(&self, folder: &Path) -> Result<(Vec<Option<PathBuf>>, bool)> {
        // Without parts the sound may still begin after the picture.
        let whole = [Cut {
            start: 0.0,
            stop: self.source.seconds().unwrap_or(LONGEST),
        }];
        let cuts = if self.parts.is_empty() {
            &whole
        } else {
            self.parts
        };
        let sounds = &self.streams.sounds;
        let mut paths = Vec::with_capacity(sounds.len());
        let mut is_complete = true;
        for (number, (track, sound)) in sounds.iter().enumerate() {
            if sound.is_copy() {
                paths.push(None);
                continue;
            }
            let mut encoding = sound.alone(track.channels);
            encoding.arguments.extend(self.options.sound(number, 0));
            let path = folder.join(format!("sound-{number}.{}", encoding.extension));
            let piece = Piece {
                path: &self.source.path,
                media: &self.source.media,
                stream: self.source.media.audio(Some(track.stream))?,
                cuts,
                is_filled: !self.parts.is_empty(),
                delay: self.delay,
            };
            let rendered = Render {
                cancel: self.cancel,
                pieces: &[piece],
                chain: self.chain,
                speed: 1.0,
                standard_volume: self.standard_volume,
                encoding: &encoding,
                is_joined: false,
                denoiser_threads: None,
                output: &path,
                tell: &|step| {
                    let share = 1.0 / sounds.len() as f64;
                    let begin = number as f64 * share;
                    (self.tell)(step.within(&(begin..begin + share)));
                },
                state: State::default(),
            }
            .run()?;
            is_complete &= !rendered.has_errors;
            paths.push(Some(path));
        }
        Ok((paths, is_complete))
    }
}
