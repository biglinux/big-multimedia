//! What each output format takes, and FFmpeg's arguments for it.

use std::fmt;

use big_media_data::i18n::i18n;
use big_os_kit::microdaemon::payload_bytes;

use crate::error::{Error, Result};
use crate::job::{BITRATES, Channels, Format, Output};
use crate::media::Stream;
use crate::render::Piece;

/// How the sound is written, and what the file must then hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Encoding {
    pub(crate) extension: &'static str,
    /// Output options, from the container to the sample rate.
    pub(crate) arguments: Vec<String>,
    /// The encoded sound goes as it is; the other fields are then empty.
    pub(crate) is_copy: bool,
    pub(crate) rate: Option<u32>,
    pub(crate) channels: Option<u32>,
    /// Least precision of the samples.
    pub(crate) bits: Option<u32>,
    /// The channel layouts the encoder takes, where it is particular.
    pub(crate) layouts: Option<&'static str>,
}

const MP3_RATES: [u32; 9] = [
    8000, 11_025, 12_000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000,
];
const OPUS_RATES: [u32; 5] = [8000, 12_000, 16_000, 24_000, 48_000];
const AAC_RATES: [u32; 13] = [
    7350, 8000, 11_025, 12_000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000, 64_000, 88_200,
    96_000,
];
/// Vorbis takes others, but above 50 kHz its encoder refuses every bitrate.
const OGG_RATES: [u32; 9] = MP3_RATES;
/// Else FFmpeg makes the blocks as long as the first piece of sound, and the
/// encoder refuses the few samples a cut may begin with.
pub(crate) const FLAC_BLOCK: [&str; 2] = ["-frame_size", "4096"];
/// Past 4 GiB the sizes of a plain WAV file no longer fit its header.
const LARGE_WAV: [&str; 2] = ["-rf64", "auto"];
/// Of more than two channels; films often have another 5.1.
pub(crate) const OPUS_LAYOUTS: &str = "3.0|quad|5.0|5.1|6.1|7.1";
const HIGHEST_RATE: u32 = 768_000;
/// The clock of every Opus file, whatever its encoder was given.
const OPUS_CLOCK: u32 = 48_000;

impl Format {
    /// The sample rates it takes, in Hz; empty for any.
    #[must_use]
    pub fn rates(self) -> &'static [u32] {
        match self {
            Self::Mp3 => &MP3_RATES,
            Self::Opus => &OPUS_RATES,
            Self::M4a => &AAC_RATES,
            Self::Ogg => &OGG_RATES,
            Self::Flac | Self::Wav | Self::Original => &[],
        }
    }

    /// The bitrates to choose from, in kbit/s; empty where nothing is lost.
    #[must_use]
    pub fn bitrates(self) -> &'static [u32] {
        match self {
            Self::Mp3 | Self::M4a | Self::Opus => &BITRATES,
            // Vorbis has no 32 kbit/s for two channels.
            Self::Ogg => &BITRATES[1..],
            Self::Flac | Self::Wav | Self::Original => &[],
        }
    }
}

/// How a file has the images attached to its sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Covers {
    /// Each as a stream of its own.
    Streams,
    /// One, as a tag: see [`cover_tag`].
    Tag,
    /// Not at all.
    Nowhere,
}

/// How FFmpeg writes covers to a file with this extension.
pub(crate) fn covers(extension: &str) -> Covers {
    match extension {
        "mp3" | "flac" | "m4a" => Covers::Streams,
        "ogg" | "opus" => Covers::Tag,
        _ => Covers::Nowhere,
    }
}

/// The front cover `image` as Ogg has it, a FLAC picture block in Base64, in
/// the text FFmpeg reads tags from.
pub(crate) fn cover_tag(image: &[u8], media_type: &str) -> Result<String> {
    const FRONT_COVER: u32 = 3;
    let length = |bytes: &[u8]| {
        u32::try_from(bytes.len())
            .map(u32::to_be_bytes)
            .map_err(std::io::Error::other)
    };
    let mut block = FRONT_COVER.to_be_bytes().to_vec();
    block.extend(length(media_type.as_bytes())?);
    block.extend(media_type.as_bytes());
    // No description, then width, height, depth and colors: zeros say unknown.
    block.extend([0; 20]);
    block.extend(length(image)?);
    block.extend(image);
    let text = fmt::from_fn(|formatter| payload_bytes::serialize(&block, formatter));
    Ok(format!(";FFMETADATA1\nMETADATA_BLOCK_PICTURE={text}\n"))
}

/// Whether an output of `pieces` has the chapters of the first one.
pub(crate) fn keeps_chapters(encoding: &Encoding, pieces: &[Piece<'_>], speed: f64) -> bool {
    // An edit moves the sound away from the times the chapters have.
    let is_edited = speed != 1.0 || !matches!(pieces, [piece] if piece.cuts.is_empty());
    !is_edited && matches!(encoding.extension, "mp3" | "m4a" | "opus" | "mka")
}

/// Bare encoded sound, with no place for tags.
pub(crate) fn is_bare(extension: &str) -> bool {
    matches!(extension, "aac" | "ac3" | "eac3" | "dts")
}

/// Bits of the integer samples of `stream`; 16 when nothing says.
fn integer_bits(stream: &Stream) -> u32 {
    // What a lossy codec stores says nothing about what it decodes to.
    if stream.bits > 0 {
        return stream.bits;
    }
    match stream.sample_format.trim_end_matches('p') {
        "u8" => 8,
        "s32" => 32,
        "s64" => 64,
        _ => 16,
    }
}

/// A sound that holds each of `streams` whole: the finest samples of any at the
/// highest rate of any.
pub(crate) fn finest<'a>(streams: impl Iterator<Item = &'a Stream> + Clone) -> Option<Stream> {
    let rate = streams.clone().map(|stream| stream.rate).max()?;
    let mut finest = streams
        .max_by_key(|stream| {
            match (
                stream.is_float_pcm(),
                stream.sample_format.trim_end_matches('p'),
            ) {
                (true, "dbl") => 64,
                (true, _) => 33,
                // What a lossy codec decodes to.
                (false, "flt" | "dbl") => 24,
                _ => integer_bits(stream),
            }
        })?
        .clone();
    finest.rate = rate;
    Some(finest)
}

/// The PCM that holds the samples of `stream` as they are.
pub(crate) fn pcm_codec(stream: &Stream) -> Result<&'static str> {
    let format = stream.sample_format.trim_end_matches('p');
    if format == "dbl" || stream.codec.starts_with("pcm_f64") {
        return Ok("pcm_f64le");
    }
    if format == "flt" || stream.codec.starts_with("pcm_f32") {
        return Ok("pcm_f32le");
    }
    match integer_bits(stream) {
        0..=8 => Ok("pcm_u8"),
        9..=16 => Ok("pcm_s16le"),
        17..=24 => Ok("pcm_s24le"),
        25..=32 => Ok("pcm_s32le"),
        _ => Err(Error::new(i18n(
            "This PCM precision cannot be preserved by the selected WAV encoder.",
        ))),
    }
}

impl Encoding {
    /// How `output` writes the sound of `stream`, with `channels` where the
    /// job sets them. `is_cut` when only parts of it are wanted.
    pub(crate) fn new(
        output: &Output,
        channels: Option<Channels>,
        stream: &Stream,
        is_cut: bool,
    ) -> Result<Self> {
        let format = if output.format == Format::Original && is_cut && stream.codec == "flac" {
            // Copied packets keep the length of the whole in the header, and
            // encoding again loses nothing.
            Format::Flac
        } else {
            output.format
        };
        let (extension, muxer, codec) = match format {
            Format::Mp3 => ("mp3", "mp3", "libmp3lame"),
            Format::Flac => ("flac", "flac", "flac"),
            Format::Ogg => ("ogg", "ogg", "libvorbis"),
            Format::Wav => ("wav", "wav", pcm_codec(stream)?),
            Format::M4a => ("m4a", "ipod", "aac"),
            Format::Opus => ("opus", "opus", "libopus"),
            Format::Original => {
                let (extension, muxer) = container_of(stream);
                return Ok(Self::copy(extension, muxer));
            }
        };
        let mut arguments = vec!["-f".into(), muxer.into(), "-c:a".into(), codec.into()];
        if format == Format::Wav {
            arguments.extend(LARGE_WAV.map(str::to_owned));
        }
        let bits = if format == Format::Flac {
            Some(flac_bits(stream, output.allow_precision_loss)?)
        } else {
            None
        };
        if let Some(bits) = bits {
            arguments.extend(FLAC_BLOCK.map(str::to_owned));
            let samples = if bits <= 16 { "s16" } else { "s32" };
            arguments.extend(["-sample_fmt".into(), samples.into()]);
            arguments.extend(["-bits_per_raw_sample".into(), bits.to_string()]);
            if bits > 24 {
                arguments.extend(["-strict".into(), "experimental".into()]);
            }
        }
        let rate = output_rate(output, stream.rate)?;
        let count = channels.map_or(stream.channels, |channels| channels as u32);
        let bitrates = format.bitrates();
        if let Some(bitrate) = output.bitrate.filter(|_| !bitrates.is_empty()) {
            if !bitrates.contains(&bitrate) {
                return Err(Error::new(i18n(
                    "The selected bitrate is not supported by this output profile.",
                )));
            }
            let bitrate = if output.bitrate_follows_channels {
                bitrate * count / 2
            } else {
                bitrate
            };
            let most = most_bitrate(format, rate, count);
            arguments.extend(["-b:a".into(), format!("{}k", bitrate.min(most))]);
        }
        if format == Format::Mp3 && count > 2 {
            return Err(Error::new(i18n(
                "MP3 supports mono or stereo. Select stereo channels or another format.",
            )));
        }
        if channels.is_some() {
            arguments.extend(["-ac".into(), count.to_string()]);
        }
        arguments.extend(["-ar".into(), rate.to_string()]);
        Ok(Self {
            extension,
            arguments,
            is_copy: false,
            rate: Some(rate),
            channels: channels.map(|_| count),
            bits,
            layouts: (format == Format::Opus && count > 2).then_some(OPUS_LAYOUTS),
        })
    }

    fn copy(extension: &'static str, muxer: &str) -> Self {
        let mut arguments = vec!["-f", muxer, "-c:a", "copy"];
        if muxer == "wav" {
            arguments.extend(LARGE_WAV);
        }
        Self {
            extension,
            arguments: arguments.into_iter().map(str::to_owned).collect(),
            is_copy: true,
            rate: None,
            channels: None,
            bits: None,
            layouts: None,
        }
    }

    /// Refuse a file whose sound is not what was asked for.
    pub(crate) fn check(&self, written: &Stream) -> Result<()> {
        let clock = if self.extension == "opus" {
            self.rate.map(|_| OPUS_CLOCK)
        } else {
            self.rate
        };
        let message = if clock.is_some_and(|rate| written.rate != rate) {
            i18n("The encoder changed the requested sample rate. No output was published.")
        } else if self.channels.is_some_and(|count| written.channels != count) {
            i18n("The encoder changed the requested channel count. No output was published.")
        } else if self.bits.is_some_and(|bits| written.bits < bits) {
            i18n(
                "This FFmpeg build cannot preserve the requested FLAC precision. Choose WAV or install a compatible FFmpeg package.",
            )
        } else {
            return Ok(());
        };
        Err(Error::new(message))
    }
}

/// The highest bitrate, in kbit/s, the encoder of `format` takes for this
/// many `channels`. libvorbis has one for each range of rates.
fn most_bitrate(format: Format, rate: u32, channels: u32) -> u32 {
    let each = match (format, rate) {
        (Format::Opus, _) => 256,
        (Format::Ogg, ..9000) => 40,
        (Format::Ogg, ..15_000) => 48,
        (Format::Ogg, ..19_000) => 96,
        (Format::Ogg, ..26_000) => 80,
        (Format::Ogg, ..40_000) => 160,
        (Format::Ogg, _) => 240,
        _ => return u32::MAX,
    };
    each * channels
}

/// Precision of the FLAC file made from `stream`.
fn flac_bits(stream: &Stream, allow_precision_loss: bool) -> Result<u32> {
    if stream.is_float_pcm() || stream.bits > 32 {
        if allow_precision_loss {
            return Ok(24);
        }
        return Err(Error::new(i18n(
            "FLAC cannot preserve this PCM representation. Choose WAV, or turn on Allow Conversion to 24-Bit PCM under Format.",
        )));
    }
    // A lossy codec decodes to floating point it never had the precision of.
    let decoded = stream.sample_format.trim_end_matches('p');
    if stream.bits == 0 && matches!(decoded, "flt" | "dbl") {
        return Ok(24);
    }
    Ok(integer_bits(stream))
}

/// The rate asked for, else the source's or the nearest the format has.
fn output_rate(output: &Output, source: u32) -> Result<u32> {
    let rates = output.format.rates();
    let rate = output.sample_rate.unwrap_or(source);
    if rate == 0 || rate > HIGHEST_RATE {
        return Err(Error::new(i18n("Select a valid output sample rate.")));
    }
    if rates.is_empty() || rates.contains(&rate) {
        return Ok(rate);
    }
    if output.sample_rate.is_some() {
        return Err(Error::new(i18n(
            "The selected codec does not support that sample rate.",
        )));
    }
    Ok(rates
        .iter()
        .copied()
        .min_by_key(|supported| supported.abs_diff(rate))
        .unwrap_or(rate))
}

/// Extension and FFmpeg container for the encoded sound of `stream` as it is.
fn container_of(stream: &Stream) -> (&'static str, &'static str) {
    match stream.codec.as_str() {
        "mp3" => ("mp3", "mp3"),
        "aac" | "alac" => ("m4a", "ipod"),
        "flac" => ("flac", "flac"),
        "vorbis" => ("ogg", "ogg"),
        "opus" => ("opus", "opus"),
        "wmav1" | "wmav2" => ("wma", "asf"),
        "ac3" => ("ac3", "ac3"),
        "eac3" => ("eac3", "eac3"),
        "dts" => ("dts", "dts"),
        "pcm_s8" => ("aiff", "aiff"),
        codec if codec.starts_with("pcm_") && codec.ends_with("be") => ("aiff", "aiff"),
        "pcm_dvd" | "pcm_bluray" => ("mka", "matroska"),
        codec if codec.starts_with("pcm_") => ("wav", "wav"),
        // Matroska takes most other codecs, and FFmpeg refuses the rest.
        _ => ("mka", "matroska"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::Media;

    fn stream(codec: &str, sample_format: &str, bits: u32, channels: u32) -> Stream {
        let report = serde_json::json!({ "streams": [{
            "index": 0, "codec_type": "audio", "codec_name": codec, "sample_fmt": sample_format,
            "bits_per_raw_sample": bits.to_string(), "sample_rate": "44100", "channels": channels,
        }]});
        Media::read(&report).unwrap().audio(None).unwrap().clone()
    }

    fn output(format: Format) -> Output {
        Output {
            format,
            bitrate: Some(192),
            bitrate_follows_channels: true,
            channels: None,
            sample_rate: None,
            allow_precision_loss: false,
            folder: None,
        }
    }

    fn option<'a>(encoding: &'a Encoding, name: &str) -> &'a str {
        let at = encoding
            .arguments
            .iter()
            .position(|argument| argument == name);
        &encoding.arguments[at.unwrap() + 1]
    }

    #[test]
    fn bitrate_is_for_two_channels() {
        for (channels, source, expected) in [
            (Some(Channels::Mono), 2, "96k"),
            (Some(Channels::Stereo), 1, "192k"),
            (None, 6, "576k"),
            (None, 1, "96k"),
        ] {
            let stream = stream("pcm_s16le", "s16", 0, source);
            let mut output = output(Format::M4a);
            let encoding = Encoding::new(&output, channels, &stream, false).unwrap();
            assert_eq!(option(&encoding, "-b:a"), expected);
            output.bitrate_follows_channels = false;
            let encoding = Encoding::new(&output, channels, &stream, false).unwrap();
            assert_eq!(option(&encoding, "-b:a"), "192k");
        }
    }

    #[test]
    fn rate_is_kept_where_the_format_has_it() {
        let stream = stream("flac", "s16", 16, 2);
        for (format, rate) in [
            (Format::Mp3, "44100"),
            (Format::Flac, "44100"),
            (Format::Opus, "48000"),
            (Format::Ogg, "44100"),
        ] {
            let encoding = Encoding::new(&output(format), None, &stream, false).unwrap();
            assert_eq!(option(&encoding, "-ar"), rate, "{format:?}");
        }
        let mut asked = output(Format::Opus);
        asked.sample_rate = Some(44_100);
        assert!(Encoding::new(&asked, None, &stream, false).is_err());
    }

    #[test]
    fn settings_a_format_cannot_take_are_refused() {
        let surround = stream("ac3", "fltp", 0, 6);
        assert!(Encoding::new(&output(Format::Mp3), None, &surround, false).is_err());
        let stereo = Some(Channels::Stereo);
        assert!(Encoding::new(&output(Format::Mp3), stereo, &surround, false).is_ok());
        let mut low = output(Format::Ogg);
        low.bitrate = Some(32);
        assert!(Encoding::new(&low, None, &surround, false).is_err());
    }

    #[test]
    fn flac_precision_follows_the_source() {
        let bits = |codec, format, bits| flac_bits(&stream(codec, format, bits, 2), false).ok();
        assert_eq!(bits("pcm_s24le", "s32", 24), Some(24));
        assert_eq!(bits("mp3", "fltp", 0), Some(24));
        assert_eq!(bits("flac", "s16", 16), Some(16));
        assert_eq!(bits("pcm_f32le", "flt", 32), None);
    }
}
