//! Presets: choices for new videos in a TOML file that people share.

use std::collections::BTreeMap;

use big_media_data::i18n::i18n;
use serde::Deserialize;
use toml::Spanned;

use super::{FfmpegOptions, FrameRate, VideoOutput};
use crate::error::{Error, Result};

/// The version of the format.
const FORMAT: u32 = 1;
/// The encoders of the processor. A card takes its pixels in an arrangement of
/// its own.
const IN_PROCESSOR: [&str; 5] = ["libx264", "libx265", "libsvtav1", "libvpx-vp9", "prores_ks"];

/// A preset. What it does not say stays as it was chosen.
///
/// The names in it are those of the settings file and of the command line.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    #[serde(default = "this_format")]
    format: u32,
    /// What it is.
    #[serde(rename = "preset")]
    pub about: About,
    /// The picture.
    #[serde(default)]
    pub video: PresetVideo,
    /// The sound.
    #[serde(default)]
    pub audio: PresetAudio,
    #[serde(default)]
    subtitles: Subtitles,
    #[serde(default)]
    container: Container,
    #[serde(default)]
    ffmpeg: Options,
    #[serde(default)]
    encoder: BTreeMap<String, Arguments>,
    #[serde(default)]
    size: Size,
    /// All its options for FFmpeg.
    #[serde(skip)]
    options: FfmpegOptions,
    /// More for each encoder.
    #[serde(skip)]
    encoder_options: BTreeMap<String, FfmpegOptions>,
}

/// What a preset tells of itself.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct About {
    /// Shown in lists.
    pub name: String,
    /// What it is good for.
    #[serde(default)]
    pub description: String,
    /// Who wrote it.
    #[serde(default)]
    pub author: String,
    /// Words to find it by.
    #[serde(default)]
    pub tags: Vec<String>,
}

/// The picture a preset makes.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresetVideo {
    /// `copy` keeps the picture as it is.
    pub codec: Option<String>,
    /// From `superlow` to `veryhigh`, or `default`.
    pub quality: Option<String>,
    /// From `ultrafast` to `veryslow`, or `default`.
    pub speed: Option<String>,
    /// What encodes.
    pub gpu: Option<String>,
    /// Width and height, such as `1920x1080`.
    pub resolution: Option<String>,
    fps: Option<f64>,
    pixel_format: Option<String>,
}

/// The sound a preset makes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresetAudio {
    /// `copy`, `reencode` or `none`.
    pub mode: Option<String>,
    /// Its codec.
    pub codec: Option<String>,
    bitrate: Option<String>,
    /// How many.
    pub channels: Option<u32>,
    sample_rate: Option<u32>,
    /// All of it at the volume of television.
    pub normalize: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Subtitles {
    mode: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Container {
    format: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Size {
    target: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct Options {
    input_options: Written,
    output_options: Written,
}

/// Options as they are typed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
struct Written(FfmpegOptions);

impl TryFrom<String> for Written {
    type Error = Error;

    fn try_from(text: String) -> Result<Self> {
        FfmpegOptions::parse(&text).map(Self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    #[serde(default)]
    args: FfmpegOptions,
}

fn this_format() -> u32 {
    FORMAT
}

/// The TOML in `text`, which is in a block of its own where an assistant wrote
/// it.
#[must_use]
pub fn preset_text(text: &str) -> &str {
    let block = |mark| {
        let (_, after) = text.split_once(mark)?;
        after.split_once("```").map(|(toml, _)| toml)
    };
    block("```toml\n")
        .or_else(|| block("```\n"))
        .unwrap_or(text)
}

/// The TOML of a preset with `name` in place of its own.
///
/// # Errors
///
/// `text` names no preset.
pub fn renamed_preset(text: &str, name: &str) -> Result<String> {
    #[derive(Deserialize)]
    struct Named {
        preset: Name,
    }
    #[derive(Deserialize)]
    struct Name {
        name: Spanned<String>,
    }
    let named: Named = read(text)?;
    let mut renamed = text.to_owned();
    let name = toml::Value::from(name).to_string();
    renamed.replace_range(named.preset.name.span(), &name);
    Ok(renamed)
}

fn read<'a, T: Deserialize<'a>>(text: &'a str) -> Result<T> {
    toml::from_str(text).map_err(|error| {
        let start = error.span().map_or(0, |span| span.start);
        let line = text.get(..start).unwrap_or("").matches('\n').count() + 1;
        Error::new(
            i18n("The preset is not valid TOML: {0}")
                .replace("{0}", &format!("{line}: {}", error.message())),
        )
    })
}

impl Preset {
    /// The most bytes one has.
    pub const MOST_BYTES: usize = 65_536;

    /// The preset in `text`.
    ///
    /// # Errors
    ///
    /// It is no preset of this format; the message names the line or the key.
    pub fn parse(text: &str) -> Result<Self> {
        if text.len() > Self::MOST_BYTES {
            return Err(Error::new(i18n("The preset text is empty or too large.")));
        }
        let mut preset: Self = read(preset_text(text))?;
        preset.about.name = preset.about.name.trim().to_owned();
        preset.check()?;
        preset.gather()?;
        Ok(preset)
    }

    fn check(&self) -> Result<()> {
        if self.format != FORMAT {
            return Err(Error::new(
                i18n("Unsupported preset format {0}; this version reads format {1}.")
                    .replace("{0}", &self.format.to_string())
                    .replace("{1}", &FORMAT.to_string()),
            ));
        }
        let Self {
            about,
            video,
            audio,
            ..
        } = self;
        let is_short = |text: &str, most| text.chars().count() <= most;
        let is_name = |text: &str| {
            let of_name = |byte: &u8| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-');
            (2..=32).contains(&text.len()) && text.as_bytes().iter().all(of_name)
        };
        for (key, is_right) in [
            (
                "[preset] name",
                !about.name.is_empty() && is_short(&about.name, 120),
            ),
            ("[preset] description", is_short(&about.description, 2000)),
            ("[preset] author", is_short(&about.author, 200)),
            (
                "[preset] tags",
                about.tags.len() <= 20 && about.tags.iter().all(|tag| is_short(tag, 40)),
            ),
            (
                "[video] codec",
                is_one(
                    &video.codec,
                    &["copy", "h264", "h265", "av1", "vp9", "prores"],
                ),
            ),
            (
                "[video] quality",
                is_one(
                    &video.quality,
                    &[
                        "default", "veryhigh", "high", "medium", "low", "verylow", "superlow",
                    ],
                ),
            ),
            (
                "[video] speed",
                is_one(
                    &video.speed,
                    &[
                        "default",
                        "ultrafast",
                        "veryfast",
                        "faster",
                        "medium",
                        "slow",
                        "veryslow",
                    ],
                ),
            ),
            (
                "[video] gpu",
                is_one(
                    &video.gpu,
                    &["auto", "software", "nvidia", "amd", "intel", "vulkan"],
                ),
            ),
            (
                "[video] resolution",
                video.resolution.as_deref().is_none_or(is_size),
            ),
            ("[video] fps", video.fps.is_none() || self.rate().is_some()),
            (
                "[video] pixel_format",
                video.pixel_format.as_deref().is_none_or(is_name),
            ),
            (
                "[audio] mode",
                is_one(&audio.mode, &["copy", "reencode", "none"]),
            ),
            (
                "[audio] codec",
                is_one(&audio.codec, &["aac", "opus", "ac3"]),
            ),
            (
                "[audio] bitrate",
                audio.bitrate.is_none()
                    || self
                        .kilobits()
                        .is_some_and(|rate| (8..=1536).contains(&rate)),
            ),
            (
                "[audio] channels",
                audio.channels.is_none_or(|count| (1..=64).contains(&count)),
            ),
            (
                "[audio] sample_rate",
                audio
                    .sample_rate
                    .is_none_or(|rate| (8000..=192_000).contains(&rate)),
            ),
            (
                "[subtitles] mode",
                is_one(&self.subtitles.mode, &["extract", "embedded", "none"]),
            ),
            (
                "[container] format",
                is_one(&self.container.format, &["mp4", "mkv", "mov", "webm"]),
            ),
            (
                "[encoder]",
                self.encoder
                    .iter()
                    .all(|(name, encoder)| is_name(name) && encoder.args.is_for_encoder()),
            ),
        ] {
            if !is_right {
                return Err(Error::new(
                    i18n("“{key}” has a value that cannot be used.").replace("{key}", key),
                ));
            }
        }
        Ok(())
    }

    /// Frames per second, when it says.
    #[must_use]
    pub fn rate(&self) -> Option<FrameRate> {
        self.video.fps.and_then(FrameRate::from_decimal)
    }

    /// Its bitrate for each sound track, in kbit/s.
    #[must_use]
    pub fn kilobits(&self) -> Option<u32> {
        let text = self.audio.bitrate.as_deref()?;
        let digits = text.trim_end_matches(['k', 'K', 'm', 'M']);
        let number: u32 = digits.parse().ok()?;
        match &text[digits.len()..] {
            "" => Some(number / 1000),
            "k" | "K" => Some(number),
            "m" | "M" => number.checked_mul(1000),
            _ => None,
        }
    }

    /// What becomes of the subtitles: `extract`, `embedded` or `none`.
    #[must_use]
    pub fn subtitles(&self) -> Option<&str> {
        self.subtitles.mode.as_deref()
    }

    /// The kind of file, by its extension.
    #[must_use]
    pub fn format(&self) -> Option<&str> {
        self.container.format.as_deref()
    }

    /// The place whose largest file it keeps to.
    #[must_use]
    pub fn target(&self) -> Option<&str> {
        self.size.target.as_deref()
    }

    /// Put its options together, those for an encoder last.
    fn gather(&mut self) -> Result<()> {
        if let Some(pixels) = &self.video.pixel_format {
            let pixels = FfmpegOptions::one("-pix_fmt", pixels)?;
            let of_each = IN_PROCESSOR.map(|name| (name.to_owned(), pixels.clone()));
            self.encoder_options.extend(of_each);
        }
        for (name, encoder) in std::mem::take(&mut self.encoder) {
            let options = self.encoder_options.remove(&name).unwrap_or_default();
            self.encoder_options
                .insert(name, options.then(encoder.args));
        }
        if let Some(rate) = self.audio.sample_rate {
            self.options = FfmpegOptions::one("-ar", &rate.to_string())?;
        }
        let Options {
            input_options,
            output_options,
        } = std::mem::take(&mut self.ffmpeg);
        self.options = std::mem::take(&mut self.options)
            .then(input_options.0)
            .then(output_options.0);
        Ok(())
    }

    /// The settings in it that may open or write a file or reach the network, as
    /// [`FfmpegOptions::reaching_out`] finds them.
    #[must_use]
    pub fn reaching_out(&self) -> Vec<String> {
        let encoders = self.encoder_options.values();
        let mut found: Vec<_> = std::iter::once(&self.options)
            .chain(encoders)
            .flat_map(FfmpegOptions::reaching_out)
            .collect();
        found.sort();
        found.dedup();
        found
    }

    /// Add its options to `output`, whose own win over them.
    pub fn add_to(&self, output: &mut VideoOutput) {
        let chosen = std::mem::take(&mut output.options);
        let encoders = self.encoder_options.iter();
        output.encoder_options = encoders
            .map(|(name, options)| (name.clone(), options.clone().without(&chosen)))
            .collect();
        output.options = self.options.clone().then(chosen);
    }
}

fn is_one(value: &Option<String>, names: &[&str]) -> bool {
    value.as_deref().is_none_or(|value| names.contains(&value))
}

fn is_size(text: &str) -> bool {
    let is_side = |side: &str| {
        side.parse()
            .is_ok_and(|side: u32| (16..=16_384).contains(&side))
    };
    text.split_once('x')
        .is_some_and(|(width, height)| is_side(width) && is_side(height))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: &str = r#"
        [preset]
        name = " For the TV "
        tags = ["tv"]
        [video]
        codec = "h265"
        fps = 23.976
        pixel_format = "yuv420p"
        [audio]
        mode = "reencode"
        bitrate = "192k"
        sample_rate = 44100
        [ffmpeg]
        output_options = "-g 30 -bf 2"
        [encoder.libx265]
        args = ["-tune", "grain", "-g", "60"]
    "#;

    #[test]
    fn a_preset_says_what_it_fixes() {
        let preset = Preset::parse(FULL).unwrap();
        assert_eq!(preset.about.name, "For the TV");
        assert_eq!(preset.video.codec.as_deref(), Some("h265"));
        assert_eq!(
            (preset.video.quality.as_deref(), preset.format()),
            (None, None)
        );
        assert_eq!(preset.kilobits(), Some(192));
        let answer = format!("Here it is:\n\n```toml\n{FULL}```\nEnjoy!");
        assert_eq!(Preset::parse(&answer).unwrap(), preset);
        for (fps, frames, seconds) in [
            ("23.976", 24000, 1001),
            ("29.97", 30000, 1001),
            ("60", 60, 1),
            ("12.5", 12500, 1000),
        ] {
            let text = FULL.replace("23.976", fps);
            let rate = Preset::parse(&text).unwrap().rate();
            assert_eq!(rate, Some(FrameRate { frames, seconds }), "{fps}");
        }
    }

    #[test]
    fn a_copy_has_another_name() {
        let name = "He said \"no\" \\ twice";
        let copy = renamed_preset(FULL, name).unwrap();
        assert_eq!(Preset::parse(&copy).unwrap().about.name, name);
        assert_eq!(copy.lines().count(), FULL.lines().count());
    }

    /// Guards: security refusal: a file from someone else.
    #[test]
    fn a_file_that_is_no_preset_is_refused() {
        let with = |more: &str| format!("[preset]\nname = \"x\"\n{more}");
        assert!(Preset::parse(&with("")).is_ok());
        for text in [
            String::new(),
            "[preset]".to_owned(),
            "[preset]\nname = ' '".to_owned(),
            format!("[preset]\nname = \"{}\"", "x".repeat(121)),
            format!("format = 2\n{}", with("")),
            with("[shell]\nrun = 'x'"),
            with("[video]\ncodec = 'h266'"),
            with("[video]\ncodec = 5"),
            with("[video]\nresolution = '0x99999'"),
            with("[video]\nfps = nan"),
            with("[video]\nfps = 1e300"),
            with("[video]\npixel_format = 'a,movie=x'"),
            with("[audio]\nbitrate = '-5k'"),
            with("[audio]\nbitrate = '99999999999k'"),
            with("[audio]\nbitrate = '900m'"),
            with("[audio]\nbitrate = 'é'"),
            with("[audio]\nchannels = 0"),
            with("[audio]\nsample_rate = -1"),
            with("[ffmpeg]\noutput_options = '-i /etc/passwd'"),
            with("[ffmpeg]\noutput_options = '-metadata title=$(id)'"),
            with("[encoder.libx264]\nargs = ['-vf', 'movie=x']"),
            with("[encoder.libx264]\nargs = '-g 1'"),
            with("[encoder.'../x']\nargs = ['-g', '1']"),
            with("name = 'twice'"),
            with(&format!("x = {}", "[".repeat(50_000))),
            with(&format!("# {}", "x".repeat(Preset::MOST_BYTES))),
        ] {
            let end = text
                .char_indices()
                .nth(80)
                .map_or(text.len(), |(end, _)| end);
            assert!(Preset::parse(&text).is_err(), "{}", &text[..end]);
        }
        let error = Preset::parse("[preset]\nname = 'x'\n\n[video]\ncodek = 'h264'");
        let error = error.unwrap_err().to_string();
        assert!(error.contains('5') && error.contains("codek"), "{error}");
    }
}
