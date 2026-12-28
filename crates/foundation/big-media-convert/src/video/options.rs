//! Options a person adds for FFmpeg, each given to the runs that it is for.

use std::borrow::Cow;
use std::fmt;
use std::iter::once;

use big_media_data::i18n::i18n;
use serde::{Deserialize, Serialize};

use super::source::VideoSource;
use super::{Encoder, Picture, Sound, Subtitles, VideoEntry};
use crate::error::{Error, Result};
use crate::job::{CutUse, Cuts};
use crate::media::Cut;

/// Bytes of text that are looked at.
const MOST_TEXT: usize = 65_536;
/// Not in any value, whose filters could otherwise hide a name from
/// [`FfmpegOptions::reaching_out`].
const FORBIDDEN: &str = ";&|`$><\\()";

/// What an option is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Use {
    /// Which stretch of the video to convert.
    Stretch,
    /// Opening the video.
    Source,
    /// Encoding the picture.
    Picture,
    /// How many bits the picture takes.
    Bits,
    /// Encoding the sound.
    Sound,
    /// Encoding the picture or the sound, as its name tells.
    Either,
    /// Writing the file.
    File,
    /// Leaving the sound out.
    NoSound,
    /// Leaving the subtitles out.
    NoSubtitles,
    /// The choices of a job have it.
    Chosen,
}

const USES: [(Use, &[&str]); 10] = [
    (Use::Stretch, &["-ss", "-sseof", "-t", "-to"]),
    (
        Use::Source,
        &[
            "-analyzeduration",
            "-err_detect",
            "-probesize",
            "-thread_queue_size",
        ],
    ),
    (
        Use::Picture,
        &[
            "-a53cc",
            "-adaptive_b",
            "-adaptive_i",
            "-aq-mode",
            "-aq-strength",
            "-aspect",
            "-async_depth",
            "-auto-alt-ref",
            "-b_ref_mode",
            "-b_strategy",
            "-bf",
            "-bits_per_mb",
            "-coder",
            "-color_primaries",
            "-color_range",
            "-color_trc",
            "-colorspace",
            "-compression_level",
            "-cpu-used",
            "-deadline",
            "-deblock",
            "-extbrc",
            "-filter_threads",
            "-flags",
            "-forced-idr",
            "-fps_mode",
            "-g",
            "-intra-refresh",
            "-keyint_min",
            "-lag-in-frames",
            "-level",
            "-look_ahead_depth",
            "-low_delay_brc",
            "-mbbrc",
            "-mbtree",
            "-me_range",
            "-multipass",
            "-nal-hrd",
            "-partitions",
            "-pix_fmt",
            "-preset",
            "-profile",
            "-psy-rd",
            "-qcomp",
            "-quality",
            "-r",
            "-rc-lookahead",
            "-refs",
            "-row-mt",
            "-s",
            "-sc_threshold",
            "-slices",
            "-spatial-aq",
            "-strict",
            "-subq",
            "-svtav1-params",
            "-temporal-aq",
            "-threads",
            "-tile-columns",
            "-tile-rows",
            "-trellis",
            "-tune",
            "-tune-content",
            "-vendor",
            "-weightp",
            "-x264-params",
            "-x264opts",
            "-x265-params",
            "-zerolatency",
        ],
    ),
    (
        Use::Bits,
        &[
            "-b",
            "-bufsize",
            "-cq",
            "-crf",
            "-global_quality",
            "-maxrate",
            "-minrate",
            "-qmax",
            "-qmin",
            "-qp",
            "-rc",
            "-rc_mode",
        ],
    ),
    (
        Use::Sound,
        &["-ac", "-ar", "-channel_layout", "-sample_fmt"],
    ),
    (Use::Either, &["-c", "-filter", "-frames"]),
    (
        Use::File,
        &[
            "-avoid_negative_ts",
            "-brand",
            "-disposition",
            "-dn",
            "-fflags",
            "-frag_duration",
            "-ignore_unknown",
            "-map_chapters",
            "-map_metadata",
            "-max_muxing_queue_size",
            "-metadata",
            "-min_frag_duration",
            "-movflags",
            "-shortest",
            "-tag",
            "-video_track_timescale",
        ],
    ),
    (Use::NoSound, &["-an"]),
    (Use::NoSubtitles, &["-sn"]),
    (
        Use::Chosen,
        &[
            "-copyts",
            "-f",
            "-filter_complex",
            "-filter_hw_device",
            "-hide_banner",
            "-hwaccel",
            "-hwaccel_output_format",
            "-itsoffset",
            "-lavfi",
            "-loglevel",
            "-map",
            "-nostats",
            "-scodec",
            "-start_at_zero",
            "-stats",
            "-vn",
        ],
    ),
];
/// Other names of an option for the picture or the sound alone.
const ALIASES: [(&str, &str); 7] = [
    ("-vcodec", "-c:v"),
    ("-acodec", "-c:a"),
    ("-vf", "-filter:v"),
    ("-af", "-filter:a"),
    ("-vframes", "-frames:v"),
    ("-aframes", "-frames:a"),
    ("-codec", "-c"),
];
/// Options without a value.
const ALONE: [&str; 11] = [
    "-an",
    "-copyts",
    "-dn",
    "-hide_banner",
    "-ignore_unknown",
    "-nostats",
    "-shortest",
    "-sn",
    "-start_at_zero",
    "-stats",
    "-vn",
];
/// Options for the picture that only encoders in the processor know, or that
/// need the frames there.
const IN_PROCESSOR: [&str; 28] = [
    "-aq-strength",
    "-auto-alt-ref",
    "-b_strategy",
    "-cpu-used",
    "-crf",
    "-deadline",
    "-deblock",
    "-intra-refresh",
    "-keyint_min",
    "-lag-in-frames",
    "-mbtree",
    "-me_range",
    "-partitions",
    "-pix_fmt",
    "-psy-rd",
    "-qcomp",
    "-row-mt",
    "-s",
    "-sc_threshold",
    "-subq",
    "-svtav1-params",
    "-trellis",
    "-tune-content",
    "-vendor",
    "-weightp",
    "-x264-params",
    "-x264opts",
    "-x265-params",
];
/// Options that hold a list of others, `name=value` between colons.
const LISTS: [&str; 4] = [
    "-svtav1-params",
    "-x264-params",
    "-x264opts",
    "-x265-params",
];

/// Options for the quality, which win over a bitrate whatever their order.
const QUALITIES: [&str; 5] = [
    "-cq:v:0",
    "-crf:v:0",
    "-global_quality:v:0",
    "-rc:v:0",
    "-rc_mode:v:0",
];

/// Options for FFmpeg, checked and in order.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(try_from = "Vec<String>", into = "Vec<String>")]
pub struct FfmpegOptions(Vec<Given>);

#[derive(Debug, Clone, PartialEq, Eq)]
struct Given {
    /// Not [`Use::Either`].
    used: Use,
    /// Without what follows the first colon, except for [`Use::File`].
    name: String,
    /// The one sound track it is for.
    track: Option<usize>,
    /// Empty for those in [`ALONE`].
    value: String,
    /// As it was written.
    written: String,
}

impl TryFrom<Vec<String>> for FfmpegOptions {
    type Error = Error;

    fn try_from(words: Vec<String>) -> Result<Self> {
        let mut given = Vec::new();
        let mut words = words.into_iter();
        while let Some(written) = words.next() {
            let (used, name, track) = known(&written)?;
            let value = if ALONE.contains(&&*name) {
                String::new()
            } else {
                words.next().unwrap_or_default()
            };
            let option = Given {
                used,
                name,
                track,
                value,
                written,
            };
            option.check()?;
            given.push(option);
        }
        Ok(Self(given))
    }
}

impl From<FfmpegOptions> for Vec<String> {
    fn from(options: FfmpegOptions) -> Self {
        let given = options.0.into_iter();
        given
            .flat_map(|given| {
                let has_value = !ALONE.contains(&&*given.name);
                once(given.written).chain(has_value.then_some(given.value))
            })
            .collect()
    }
}

/// As [`FfmpegOptions::parse`] reads them.
impl fmt::Display for FfmpegOptions {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let words = Vec::from(self.clone());
        for (place, word) in words.iter().enumerate() {
            if place > 0 {
                formatter.write_str(" ")?;
            }
            let quote = if !word.contains(|character: char| {
                character.is_whitespace() || matches!(character, '\'' | '"')
            }) {
                ""
            } else if word.contains('\'') {
                "\""
            } else {
                "'"
            };
            for (place, piece) in word.split('"').enumerate() {
                if place > 0 {
                    // The one kind of quotes cannot be within itself.
                    formatter.write_str("'\"'")?;
                }
                write!(formatter, "{quote}{piece}{quote}")?;
            }
        }
        Ok(())
    }
}

impl FfmpegOptions {
    /// The options in `text`, where quotes keep a value with spaces together.
    ///
    /// # Errors
    ///
    /// Something in it is no option, lacks its value, or is for the choices of
    /// a [`super::VideoOutput`].
    pub fn parse(text: &str) -> Result<Self> {
        words(text)?.try_into()
    }

    /// The names a person may write, without the `:v` or `:a` some need.
    pub fn names() -> impl Iterator<Item = &'static str> {
        let given = USES.iter().filter(|(used, _)| *used != Use::Chosen);
        given.flat_map(|(_, names)| names.iter().copied())
    }

    /// Whether there is none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// These, then `others`, which win over them.
    #[must_use]
    pub fn then(mut self, others: Self) -> Self {
        self.0.extend(others.0);
        self
    }

    /// The option `name` for the picture or the sound.
    pub(super) fn one(name: &str, value: &str) -> Result<Self> {
        vec![name.to_owned(), value.to_owned()].try_into()
    }

    /// Without those that `others` choose, too.
    pub(super) fn without(mut self, others: &Self) -> Self {
        let is_theirs = |given: &Given| others.0.iter().any(|other| other.name == given.name);
        self.0.retain(|given| !is_theirs(given));
        self
    }

    /// Whether all of them are for the encoder of a picture.
    pub(super) fn is_for_encoder(&self) -> bool {
        let is_for = |given: &Given| {
            matches!(given.used, Use::Picture | Use::Bits) && given.name != "-filter"
        };
        self.0.iter().all(is_for)
    }

    /// Whether they choose a stretch of the video.
    #[must_use]
    pub fn has_stretch(&self) -> bool {
        self.has(Use::Stretch)
    }

    /// Whether some are for encoding the picture.
    #[must_use]
    pub fn changes_picture(&self) -> bool {
        self.has(Use::Picture) || self.has(Use::Bits)
    }

    /// Whether some are for encoding the sound.
    pub(super) fn changes_sound(&self) -> bool {
        self.has(Use::Sound)
    }

    /// Whether some do nothing to a video card's encoder.
    fn need_processor(&self) -> bool {
        self.0.iter().any(|given| {
            matches!(given.used, Use::Picture | Use::Bits) && IN_PROCESSOR.contains(&&*given.name)
        })
    }

    /// Whether some may leave out what no check of the new file finds: a filter
    /// that ends the picture before the sound, fewer pictures or channels.
    pub(super) fn may_leave_out(&self) -> bool {
        self.0.iter().any(|given| match &*given.name {
            "-ac" | "-ar" | "-channel_layout" | "-frames" | "-map_chapters" | "-map_metadata"
            | "-r" | "-s" | "-shortest" => true,
            "-filter" => !keeps_all(&given.value),
            _ => false,
        })
    }

    /// Whether the tags of the source are not simply taken over.
    pub(super) fn replace_tags(&self) -> bool {
        self.0.iter().any(|given| given.name == "-map_metadata")
    }

    /// The stretch they choose of a video that ends at the second `end`.
    fn stretch(&self, end: Option<f64>) -> Result<Option<Cut>> {
        let at = |name: &str| {
            let given = self.0.iter().rfind(|given| given.name == name)?;
            seconds(&given.value)
        };
        if !self.has_stretch() {
            return Ok(None);
        }
        let end = end.ok_or_else(|| {
            Error::new(i18n(
                "The length of this video is unknown. Remove “-ss”, “-sseof”, “-t” and “-to” from the additional options.",
            ))
        });
        let start = match (at("-ss"), at("-sseof")) {
            (Some(start), _) => start,
            (None, Some(before)) => (end.clone()? + before).max(0.0),
            (None, None) => 0.0,
        };
        let stop = match (at("-t"), at("-to")) {
            (Some(length), _) => start + length,
            (None, Some(stop)) => stop,
            (None, None) => end.clone()?,
        };
        let stop = end.map_or(stop, |end| stop.min(end));
        if stop <= start {
            return Err(Error::new(i18n(
                "The additional options leave nothing of this video. Check “-ss”, “-sseof”, “-t” and “-to”.",
            )));
        }
        Ok(Some(Cut { start, stop }))
    }

    /// For the input that is the source.
    pub(super) fn source(&self) -> Vec<String> {
        self.of(Use::Source).flat_map(Given::pair).collect()
    }

    /// Add those for the picture to the `options` of its encoder. Those for its
    /// bits do not count where its bitrate `is_set`.
    pub(super) fn add_picture(&self, options: &mut Vec<String>, is_set: bool) {
        let has = |name: &str| self.0.iter().any(|given| given.name == name);
        let has_bits = !is_set && (has("-b") || has("-qp"));
        // H.264 has a profile for each arrangement of the pixels.
        let is_usual = matches!(self.pixels(), None | Some("yuv420p" | "nv12"));
        let pairs = options.as_chunks::<2>().0.iter();
        *options = pairs
            .filter(|[name, value]| match name.as_str() {
                "-profile:v:0" => value != "high" || is_usual,
                name => !has_bits || !QUALITIES.contains(&name),
            })
            .flatten()
            .cloned()
            .collect();
        let given = self.0.iter().filter(|given| match given.used {
            Use::Picture => given.name != "-filter",
            Use::Bits => !is_set,
            _ => false,
        });
        for given in given {
            let name = match given.name.as_str() {
                // For all of FFmpeg.
                "-filter_threads" => given.name.clone(),
                name => format!("{name}:v:0"),
            };
            let same = options.iter().position(|option| *option == name);
            match same.and_then(|place| options.get_mut(place + 1)) {
                Some(ours) if LISTS.contains(&&*given.name) => {
                    ours.push(':');
                    ours.push_str(&given.value);
                }
                _ => options.extend([name, given.value.clone()]),
            }
        }
    }

    /// How the pixels of the picture are to be arranged.
    pub(super) fn pixels(&self) -> Option<&str> {
        let given = self.0.iter().rfind(|given| given.name == "-pix_fmt")?;
        Some(&given.value)
    }

    pub(super) fn picture_filters(&self) -> Vec<String> {
        self.filters(Use::Picture)
    }

    pub(super) fn sound_filters(&self) -> Vec<String> {
        self.filters(Use::Sound)
    }

    /// For the sound track `track` of the file, as the track `number` of an
    /// output.
    pub(super) fn sound(&self, track: usize, number: usize) -> Vec<String> {
        self.of(Use::Sound)
            .filter(|given| given.name != "-filter")
            .filter(|given| given.track.is_none_or(|only| only == track))
            .flat_map(|given| [format!("{}:a:{number}", given.name), given.value.clone()])
            .collect()
    }

    /// For the run that writes the file.
    pub(super) fn file(&self) -> Vec<String> {
        self.of(Use::File).flat_map(Given::pair).collect()
    }

    /// The settings in them that may reach files, other programs or the
    /// network: filters whole, and parameters as `name=value`.
    #[must_use]
    pub fn reaching_out(&self) -> Vec<String> {
        let mut found: Vec<String> = Vec::new();
        for given in &self.0 {
            let reaching: Vec<&str> = if given.name == "-filter" {
                let filters = split(&given.value, ',');
                filters
                    .into_iter()
                    .filter(|one| filter_reaches(one))
                    .collect()
            } else if LISTS.contains(&&*given.name) {
                let is_svt = given.name == "-svtav1-params";
                let parameters = given.value.split(':');
                let reaches = |one: &&str| parameter_reaches(one, is_svt);
                parameters.filter(reaches).collect()
            } else {
                Vec::new()
            };
            for one in reaching {
                let one = one.trim();
                if !found.iter().any(|other| other == one) {
                    found.push(one.to_owned());
                }
            }
        }
        found
    }

    fn has(&self, used: Use) -> bool {
        self.of(used).next().is_some()
    }

    fn of(&self, used: Use) -> impl Iterator<Item = &Given> {
        self.0.iter().filter(move |given| given.used == used)
    }

    fn filters(&self, used: Use) -> Vec<String> {
        self.of(used)
            .filter(|given| given.name == "-filter")
            .map(|given| given.value.clone())
            .collect()
    }
}

impl VideoSource {
    /// `entry` as its additional options change what it asks of the program.
    pub(super) fn with_options<'a>(&self, entry: &'a VideoEntry) -> Result<Cow<'a, VideoEntry>> {
        let options = &entry.output.options;
        if options.is_empty() {
            return Ok(Cow::Borrowed(entry));
        }
        let mut entry = entry.clone();
        if let Some(cut) = options.stretch(self.seconds())? {
            if !entry.clip.cuts.is_empty() || entry.film.is_some() {
                return Err(Error::new(i18n(
                    "This video has marked parts. Remove “-ss”, “-sseof”, “-t” and “-to” from the additional options.",
                )));
            }
            entry.clip.cuts = vec![cut];
            entry.output.marked = Cuts {
                used_for: CutUse::Together,
                in_marked_order: false,
            };
        }
        if options.has(Use::NoSound) {
            entry.output.sound = Sound::None;
        }
        if options.has(Use::NoSubtitles) && entry.output.subtitles != Subtitles::Alone {
            entry.output.subtitles = Subtitles::None;
        }
        if options.changes_picture()
            && let Picture::Encoded(encoding) = &mut entry.output.picture
        {
            encoding.is_forced = true;
        }
        if options.need_processor() && entry.output.encoder == Encoder::Automatic {
            entry.output.encoder = Encoder::Processor;
        }
        Ok(Cow::Owned(entry))
    }
}

impl Given {
    /// Refuse a value FFmpeg could take for something else.
    fn check(&self) -> Result<()> {
        if ALONE.contains(&&*self.name) {
            return Ok(());
        }
        let Self { name, value, .. } = self;
        if value.is_empty() {
            return Err(self.refused(&i18n("“{option}” needs a value.")));
        }
        if value.contains(|one: char| one.is_control() || FORBIDDEN.contains(one)) {
            return Err(self.refused(&i18n(
                "The value of “{option}” has a character that is not allowed.",
            )));
        }
        let is_negative = value.starts_with('-');
        let is_right = match (self.used, name.as_str()) {
            (Use::Stretch, "-sseof") => is_negative && seconds(value).is_some(),
            (Use::Stretch, _) => !is_negative && seconds(value).is_some(),
            (Use::File, name) if name.starts_with("-disposition") => true,
            // It becomes part of a filter.
            (_, "-pix_fmt") => value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'),
            _ if name == "-c" && value == "copy" => return Err(self.chosen()),
            _ => !is_negative || value.parse::<f64>().is_ok(),
        };
        is_right.then_some(()).ok_or_else(|| {
            self.refused(&i18n(
                "The value of “{option}” is not one that FFmpeg takes.",
            ))
        })
    }

    fn refused(&self, why: &str) -> Error {
        refused(why, &self.written)
    }

    fn chosen(&self) -> Error {
        chosen(&self.written)
    }

    fn pair(&self) -> Vec<String> {
        let mut pair = vec![self.name.clone()];
        if !ALONE.contains(&&*self.name) {
            pair.push(self.value.clone());
        }
        pair
    }
}

fn refused(why: &str, written: &str) -> Error {
    Error::new(why.replace("{option}", written))
}

fn chosen(written: &str) -> Error {
    refused(
        &i18n(
            "The other options of the program already choose “{option}”. Remove it from the additional options.",
        ),
        written,
    )
}

/// What the option `written` is for, its own name and the one sound track it
/// is for.
fn known(written: &str) -> Result<(Use, String, Option<usize>)> {
    let unknown = || {
        refused(
            &i18n("The FFmpeg option “{option}” is not allowed. Remove it to continue."),
            written,
        )
    };
    let alias = ALIASES.iter().find(|(alias, _)| *alias == written);
    let (base, specifier) = match alias.map_or(written, |(_, name)| name).split_once(':') {
        Some(("-codec", specifier)) => ("-c", Some(specifier)),
        Some((base, specifier)) => (base, Some(specifier)),
        None => (alias.map_or(written, |(_, name)| name), None),
    };
    let used = USES
        .iter()
        .find(|(_, names)| names.contains(&base))
        .map(|(used, _)| *used)
        .ok_or_else(unknown)?;
    let is_per_track = matches!(used, Use::Picture | Use::Bits | Use::Sound | Use::Either);
    let used = match (used, specifier) {
        (Use::Chosen, _) | (Use::Either, None) => return Err(chosen(written)),
        (Use::Either, Some(kind)) if kind.starts_with('s') => return Err(chosen(written)),
        (used, None) => return Ok((used, base.to_owned(), None)),
        (Use::File, Some(specifier)) => {
            let is_plain = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b':' | b'_');
            if specifier.is_empty() || !specifier.bytes().all(is_plain) {
                return Err(unknown());
            }
            return Ok((used, format!("{base}:{specifier}"), None));
        }
        (Use::Sound | Use::Either, Some("v" | "v:0" | "V")) => Use::Picture,
        (used, Some("v" | "v:0" | "V")) if is_per_track => used,
        (_, Some("a")) if is_per_track => Use::Sound,
        (_, Some(specifier)) if is_per_track && base != "-filter" => {
            let track = specifier.strip_prefix("a:").and_then(|at| at.parse().ok());
            return Ok((
                Use::Sound,
                base.to_owned(),
                Some(track.ok_or_else(unknown)?),
            ));
        }
        _ => return Err(unknown()),
    };
    Ok((used, base.to_owned(), None))
}

/// `text` in words, as a shell takes them apart.
fn words(text: &str) -> Result<Vec<String>> {
    if text.len() > MOST_TEXT {
        return Err(Error::new(i18n("The additional options are too long.")));
    }
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    for character in text.chars() {
        match quote {
            Some(open) if open == character => quote = None,
            None if matches!(character, '\'' | '"') => {
                quote = Some(character);
                word.get_or_insert_default();
            }
            None if character.is_whitespace() => words.extend(word.take()),
            _ => word.get_or_insert_default().push(character),
        }
    }
    if quote.is_some() {
        return Err(Error::new(i18n(
            "A quote in the additional options has no end.",
        )));
    }
    words.extend(word);
    Ok(words)
}

/// The seconds in a time as FFmpeg takes it: `90`, `1:30`, `00:01:30.5` or
/// `500ms`.
fn seconds(text: &str) -> Option<f64> {
    let (sign, text) = match text.strip_prefix('-') {
        Some(text) => (-1.0, text),
        None => (1.0, text),
    };
    let number = |text: &str| {
        let is_plain = text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.');
        is_plain.then(|| text.parse::<f64>().ok())?
    };
    let units = [("ms", 1e-3), ("us", 1e-6), ("s", 1.0)];
    let with_unit = units.into_iter().find_map(|(unit, seconds)| {
        let number = number(text.strip_suffix(unit)?)?;
        Some(number * seconds)
    });
    let seconds = with_unit.or_else(|| {
        let mut parts = text.split(':');
        let first = number(parts.next()?)?;
        let rest: Vec<_> = parts.map(number).collect::<Option<_>>()?;
        (rest.len() <= 2).then(|| rest.iter().fold(first, |sum, part| sum * 60.0 + part))
    })?;
    Some(sign * seconds)
}

/// Filters that read or write files, load code, or take commands from outside.
const REACHING_FILTERS: [&str; 41] = [
    "amovie",
    "arnndn",
    "asendcmd",
    "asr",
    "ass",
    "azmq",
    "cellauto",
    "cover_rect",
    "derain",
    "dnn_classify",
    "dnn_detect",
    "dnn_processing",
    "find_rect",
    "flite",
    "frei0r",
    "frei0r_src",
    "fsync",
    "ladspa",
    "lensfun",
    "libvmaf",
    "life",
    "lut1d",
    "lut3d",
    "lv2",
    "movie",
    "nnedi",
    "ocr",
    "openclsrc",
    "program_opencl",
    "removelogo",
    "sendcmd",
    "signature",
    "sofalizer",
    "sr",
    "subtitles",
    "vidstabdetect",
    "vidstabtransform",
    "vmafmotion",
    "whisper",
    "xfade_opencl",
    "zmq",
];
/// Filters in which a value without a name can be that of a file.
const UNNAMED_FILES: [&str; 11] = [
    "ametadata",
    "curves",
    "deshake",
    "drawtext",
    "firequalizer",
    "libplacebo",
    "metadata",
    "psnr",
    "ssim",
    "ssim360",
    "xpsnr",
];
/// Options of filters that name a file without saying so.
const FILE_OPTIONS: [&str; 11] = [
    "cover",
    "debug_kdtree",
    "destination",
    "fontsdir",
    "input",
    "model",
    "object",
    "plot",
    "result",
    "shader",
    "sofa",
];
/// Parameters of x264 and x265 that name a file, or have one written.
const FILE_PARAMETERS: [&str; 17] = [
    "analysis-load",
    "analysis-save",
    "aom-film-grain",
    "cqmfile",
    "csv",
    "csv-log-level",
    "dhdr10-info",
    "dolby-vision-rpu",
    "dump-yuv",
    "film-grain",
    "opencl-clbin",
    "pass",
    "qpfile",
    "recon",
    "scaling-list",
    "stats",
    "zonefile",
];

/// Filters that show all of the picture and play all of the sound.
const WHOLE_FILTERS: [&str; 17] = [
    "acompressor",
    "alimiter",
    "aresample",
    "bass",
    "bwdif",
    "dynaudnorm",
    "equalizer",
    "hflip",
    "hqdn3d",
    "loudnorm",
    "setdar",
    "setsar",
    "transpose",
    "treble",
    "unsharp",
    "vflip",
    "yadif",
];

/// Whether nothing of the source is lost in `filters`. In doubt it is: that
/// keeps the original.
fn keeps_all(filters: &str) -> bool {
    let is_whole = |filter: &str| WHOLE_FILTERS.contains(&&*name_and_options(filter).0);
    split(filters, ',').into_iter().all(is_whole)
}

/// The name of `filter`, one of a graph, and what follows it.
fn name_and_options(filter: &str) -> (String, &str) {
    let bare = without_labels(filter);
    let (name, options) = match split(bare, '=').as_slice() {
        [] | [_] => (bare, ""),
        [name, ..] => (*name, &bare[name.len() + 1..]),
    };
    let name = name.replace('\'', "");
    // `scale@one` is a filter with a name of its own.
    let name = name.trim().split('@').next().unwrap_or_default();
    (name.to_owned(), options)
}

/// Whether `filter`, one of a graph, may reach out. In doubt it does: that
/// costs a question.
fn filter_reaches(filter: &str) -> bool {
    let (name, options) = name_and_options(filter);
    let name = &*name;
    let is_name = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    if name.is_empty() || !name.bytes().all(is_name) || REACHING_FILTERS.contains(&name) {
        return true;
    }
    // FFmpeg takes the quotes away before it takes the options apart.
    let options = options.replace('\'', "");
    options
        .split(':')
        .filter(|_| !options.is_empty())
        .any(|option| match option.split_once('=') {
            Some((key, value)) if is_option_name(key) => {
                names_file(key.trim()) || is_elsewhere(value)
            }
            _ => UNNAMED_FILES.contains(&name) || is_elsewhere(option),
        })
}

fn is_option_name(key: &str) -> bool {
    let is_part = |byte: u8| byte.is_ascii_alphanumeric() || b"_./-".contains(&byte);
    key.trim().bytes().all(is_part)
}

/// `filter` without the names of its inputs and outputs in brackets.
fn without_labels(filter: &str) -> &str {
    let mut bare = filter.trim();
    while let Some(label) = bare.strip_prefix('[')
        && let Some((_, rest)) = label.split_once(']')
    {
        bare = rest.trim_start();
    }
    while let Some(label) = bare.strip_suffix(']')
        && let Some((rest, _)) = label.rsplit_once('[')
    {
        bare = rest.trim_end();
    }
    bare
}

/// Whether `parameter`, `name=value` of an encoder, may reach out.
fn parameter_reaches(parameter: &str, is_svt: bool) -> bool {
    let parameter = parameter.replace(['\'', '"'], "");
    let (name, value) = parameter.split_once('=').unwrap_or((&parameter, ""));
    let name = name.trim().to_ascii_lowercase().replace('_', "-");
    let name = name.trim_prefix("no-");
    // Its film grain is a number.
    let is_listed = if is_svt {
        ["fgs-table", "pass", "stats"].contains(&name)
    } else {
        FILE_PARAMETERS.contains(&name)
    };
    is_listed || names_file(name) || is_elsewhere(value)
}

/// Whether an option called `name` takes a file, such as `stats_file` or
/// `/text`, but not `profile`.
fn names_file(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let has = |part| name.replace("profile", "").contains(part);
    name.starts_with('/') || FILE_OPTIONS.contains(&&*name) || has("file") || has("path")
}

/// Whether `value` is a place away from here, or an address such as `http:x`.
fn is_elsewhere(value: &str) -> bool {
    let value = value.replace('\'', "");
    let value = value.trim();
    let has_scheme = value.split_once(':').is_some_and(|(scheme, rest)| {
        scheme.starts_with(|first: char| first.is_ascii_alphabetic())
            && scheme
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"+.-".contains(&byte))
            && !rest.starts_with(char::is_whitespace)
            && !rest.is_empty()
    });
    value.starts_with(['/', '~']) || value.contains("..") || has_scheme
}

/// `text` at each `separator` outside single quotes, which stay.
fn split(text: &str, separator: char) -> Vec<&str> {
    let mut is_quoted = false;
    text.split(|character: char| {
        is_quoted ^= character == '\'';
        character == separator && !is_quoted
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(text: &str) -> FfmpegOptions {
        FfmpegOptions::parse(text).unwrap_or_else(|error| panic!("{text}: {error}"))
    }

    #[test]
    fn options_that_may_lose_something_are_known() {
        for (text, may) in [
            ("-crf 20 -vf 'yadif, hflip' -af loudnorm", false),
            ("-vf scale=16:16", true),
            ("-vf eq=brightness=-1", true),
            ("-af volume=0", true),
            ("-r 1", true),
            ("-s 2x2", true),
            ("-ac 1", true),
            ("-map_metadata -1", true),
            ("-vf hflip,trim=end=1", true),
            ("-af atrim=end=1", true),
            ("-shortest", true),
            ("-frames:v 5", true),
            ("-map_chapters -1", true),
        ] {
            assert_eq!(parsed(text).may_leave_out(), may, "{text}");
        }
    }

    #[test]
    fn each_option_goes_to_its_run() {
        let options = parsed(
            "-crf 20 -vf 'scale=640:-2, hflip' -b:a:1 96k -ar 44100 -metadata title='My film' \
             -shortest -x265-params aq-mode=3 -err_detect ignore_err -profile:a aac_low",
        );
        let mut picture = vec!["-x265-params:v:0".to_owned(), "fps=30/1".to_owned()];
        options.add_picture(&mut picture, false);
        assert_eq!(
            picture,
            ["-x265-params:v:0", "fps=30/1:aq-mode=3", "-crf:v:0", "20"]
        );
        let mut limited = Vec::new();
        options.add_picture(&mut limited, true);
        assert_eq!(limited, ["-x265-params:v:0", "aq-mode=3"]);
        let ours = ["-rc:v:0", "vbr", "-cq:v:0", "24", "-tune:v:0", "hq"];
        let mut by_bitrate = ours.map(str::to_owned).to_vec();
        parsed("-b:v 5M").add_picture(&mut by_bitrate, false);
        assert_eq!(by_bitrate, ["-tune:v:0", "hq", "-b:v:0", "5M"]);
        assert_eq!(options.picture_filters(), ["scale=640:-2, hflip"]);
        assert_eq!(
            options.sound(0, 0),
            ["-ar:a:0", "44100", "-profile:a:0", "aac_low"]
        );
        assert_eq!(options.sound(1, 0)[..2], ["-b:a:0", "96k"]);
        assert_eq!(options.file(), ["-metadata", "title=My film", "-shortest"]);
        assert_eq!(options.source(), ["-err_detect", "ignore_err"]);
        assert!(options.need_processor() && !parsed("-g 30 -b:v 5M").need_processor());
    }

    #[test]
    fn options_come_back_as_they_were_written() {
        for text in [
            "",
            "-ss 1 -t 2 -threads 1",
            "-metadata title='A sample title' -sn",
            "-metadata title=\"Ana's\" -disposition:a:0 -default",
            "-metadata title='a \"b\" c'",
            "-metadata title=\"it's \"'\"'\"x\"'\"'",
            "-strict -2 -vf hflip -acodec aac",
        ] {
            let options = parsed(text);
            assert_eq!(parsed(&options.to_string()), options, "{text}");
            let words = Vec::from(options.clone());
            assert_eq!(FfmpegOptions::try_from(words), Ok(options), "{text}");
        }
        assert_eq!(parsed("-ss 60  -t '30'").to_string(), "-ss 60 -t 30");
    }

    /// Guards: security refusal: nothing but options FFmpeg takes for these runs.
    #[test]
    fn what_is_no_option_is_refused() {
        for text in [
            "out.mp4",
            "-y out.mp4",
            "-i secret.mp4",
            "-threads 1 out.mp4",
            "-metadata title=x out.mp4",
            "-t",
            "-ss -t 1",
            "-t 1;touch x",
            "-t 'unterminated",
            "-metadata title=$(x)",
            "-metadata ''",
            "-metadata 'title=a\nb'",
            "-metadata title=a\\b",
            "-threads 1\0",
            "-filter_complex_script /tmp/filter",
            "-/filter:v /tmp/filter",
            "-unknown:value 1",
            "-init_hw_device vaapi=x:/dev/sda",
            "-crf:s 1",
            "-crf:v:1 1",
            "-filter:a:1 volume=1",
            "-metadata: x=y",
            "-metadata:s=/x x=y",
            "-t nan",
            "-t 1:2:3:4",
            "-ss 1e5",
            "-sseof 3",
            "-pix_fmt yuv420p,movie=x",
        ] {
            assert!(FfmpegOptions::parse(text).is_err(), "{text}");
        }
        let long = "-threads 1 ".repeat(MOST_TEXT / 11 + 1);
        assert!(FfmpegOptions::parse(&long).is_err());
    }

    #[test]
    fn what_the_program_chooses_says_so() {
        for text in [
            "-c copy",
            "-c:v copy",
            "-acodec copy",
            "-map 0",
            "-f mp4",
            "-c:s ass",
            "-hwaccel auto",
            "-vn",
        ] {
            let error = FfmpegOptions::parse(text).unwrap_err().to_string();
            assert!(error.contains("other options"), "{text}: {error}");
        }
    }

    #[test]
    fn a_stretch_is_what_ffmpeg_would_take() {
        let stretch = |text: &str| {
            let cut = parsed(text).stretch(Some(100.0)).unwrap();
            cut.map(|cut| (cut.start, cut.stop))
        };
        assert_eq!(stretch("-threads 1"), None);
        for (text, start, stop) in [
            ("-ss 60 -t 30", 60.0, 90.0),
            ("-ss 1:00 -to 00:01:10.5", 60.0, 70.5),
            ("-ss 500ms", 0.5, 100.0),
            ("-t 200", 0.0, 100.0),
            ("-sseof -10", 90.0, 100.0),
        ] {
            assert_eq!(stretch(text), Some((start, stop)), "{text}");
        }
        assert!(parsed("-ss 5").stretch(None).is_err());
        for text in ["-ss 100", "-ss 60 -to 30"] {
            let error = parsed(text).stretch(Some(100.0)).unwrap_err();
            assert!(error.to_string().contains("nothing"), "{text}: {error}");
        }
        assert!(parsed("-ss 5 -t 1").stretch(None).is_ok());
    }

    /// Guards: security refusal: imported options that reach files are told of.
    #[test]
    fn settings_that_reach_files_are_found() {
        for text in [
            "-af ladspa=file=/tmp/evil.so:plugin=x",
            "-af ladspa=evil",
            "-vf drawtext=textfile=/etc/passwd",
            "-vf sendcmd=f=cmds,scale=1:1",
            "-vf \"scale=1:1,'mo''vie'=secret.mp4\"",
            "-filter:a volume=1,azmq",
            "-vf [in]subtitles=f=secret.srt",
            "-vf drawtext=fontsize=9:/text=/etc/passwd",
            "-vf vidstabdetect",
            "-vf vmafmotion=stats_file=s.log",
            "-vf drawtext=fontfile=../../f.ttf:text=a",
            "-vf drawtext=f.ttf",
            "-vf ssim360=s.log",
            "-vf libplacebo=custom_shader_path=s.glsl",
            "-vf curves=plot=c.plt",
            "-vf hue=h=/etc/x",
            "-vf scale@a=1:1,metadata=mode=print:file=m.txt",
            "-vf [in]scale=1:1[a],movie=x",
            "-vf \"hue=h='http://x'\"",
            "-vf \"metadata=mode='4:file=out.txt'\"",
            "-x264-params stats=/tmp/x.log",
            "-x264-params keyint=60:pass=1",
            "-x264-params dump_yuv=out.yuv",
            "-x265-params 'csv=out.csv:csv-log-level=2'",
            "-x265-params \"'Stats'=x\"",
            "-x265-params:v:0 crf=20:lambda-file=l.txt",
            "-svtav1-params fgs-table=grain.tbl",
            "-svtav1-params tune=0:stat-file=s",
            "-x264-params keyint=../x",
        ] {
            assert!(!parsed(text).reaching_out().is_empty(), "{text}");
        }
        for text in [
            "-vf scale=iw/2:-2,setpts=PTS/1.5,fps=30000/1001",
            "-vf \"drawtext=text='Hello, world':fontsize=20:x=10:y=10\"",
            "-vf yadif,hqdn3d,unsharp,eq=contrast=1.1",
            "-vf curves=preset=vintage",
            "-af loudnorm=I=-16:TP=-1.5,aresample=48000",
            "-svtav1-params film-grain=8:tune=0",
            "-x264-params profile=high:no-scenecut=1 -x265-params aq-mode=3:psy-rd=2.0",
            "-metadata comment=/etc/passwd -movflags +faststart",
        ] {
            assert_eq!(parsed(text).reaching_out(), [""; 0], "{text}");
        }
        assert_eq!(
            parsed("-vf scale=640:-2,vidstabdetect=result=.bashrc,hflip").reaching_out(),
            ["vidstabdetect=result=.bashrc"]
        );
        assert_eq!(
            parsed("-x264-params keyint=60:pass=1").reaching_out(),
            ["pass=1"]
        );
    }
}
