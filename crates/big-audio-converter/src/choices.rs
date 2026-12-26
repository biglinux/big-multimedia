//! What the person chose, and its file.
//!
//! The file is the one the program had before this one, with its keys: a
//! number or a switch may be there as text, and what this version does not
//! know stays in it.

use std::path::{Path, PathBuf};

use big_audio_effects::equalizer::EQ_BAND_COUNT;
use big_audio_effects::noise_reduction::NoiseModel;
use big_media_convert::{
    BITRATES, Channels, CutUse, Cuts, Effects, Entry, Format, Job, Noise, Originals, Output,
};
use big_media_data::deferred::{Document, Phase};
use big_os_kit::file_io;
use serde_json::{Map, Value};

use crate::pauses::LENGTHS;

/// How far each step of Lift Quiet Parts goes; the first is off.
pub const COMPRESSOR_STEPS: [f64; 4] = [0.0, 0.35, 0.65, 1.0];
const DEFAULT_BITRATE: u32 = 192;
/// The gains the equalizer's sliders reach, in dB.
const MOST_GAIN: f64 = 12.0;
/// The noise models by the names of the file, and the attenuation in dB that
/// is 100 % in it.
const NOISE_MODELS: [(NoiseModel, &str, f64); 2] = [
    (NoiseModel::DeepFilterNet3, "dfn3", 24.0),
    (NoiseModel::DpdfNet2, "dpdfnet", 48.0),
];

/// Formats in the order they are offered: those people ask for by name first,
/// the one that ignores every other choice last. The names are the file's.
pub const FORMATS: [(Format, &str); 7] = [
    (Format::Mp3, "mp3"),
    (Format::M4a, "m4a"),
    (Format::Opus, "opus"),
    (Format::Flac, "flac"),
    (Format::Wav, "wav"),
    (Format::Ogg, "ogg"),
    (Format::Original, "copy"),
];

/// The sample rates offered for `format`, in Hz.
#[must_use]
pub fn sample_rates(format: Format) -> &'static [u32] {
    // What people ask for, where the format takes any.
    const COMMON: [u32; 10] = [
        8000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000, 88_200, 96_000, 192_000,
    ];
    match format.rates() {
        [] => &COMMON,
        rates => rates,
    }
}

/// Every choice that outlives the window.
#[derive(Debug, Clone, PartialEq)]
pub struct Choices {
    pub format: Format,
    /// In kbit/s, one of [`BITRATES`].
    pub bitrate: u32,
    pub bitrate_follows_channels: bool,
    pub channels: Option<Channels>,
    /// In Hz.
    pub sample_rate: Option<u32>,
    pub allow_precision_loss: bool,
    /// `None` saves beside each source.
    pub folder: Option<PathBuf>,
    pub removes_originals: bool,
    /// Removing a file deletes it, without the Trash.
    pub skips_trash: bool,
    pub standard_volume: bool,
    /// Place in [`COMPRESSOR_STEPS`].
    pub compressor: usize,
    /// 1 leaves the volume as it is; up to 10.
    pub volume: f64,
    /// 1 is the speed of the source; from 0.1 to 5.
    pub speed: f64,
    pub noise_model: NoiseModel,
    /// From 0, which is off, to 1.
    pub noise_strength: f64,
    /// Silence what is not a voice, from 1 to 5; 0 is off.
    pub voice_only: u8,
    /// The least pause that is removed, in seconds.
    pub pause_length: f64,
    /// How clear a voice must be not to count as a pause, from 1 to 5.
    pub voice_sensitivity: u8,
    /// In dB.
    pub equalizer: [f64; EQ_BAND_COUNT],
    /// The file after the one heard plays next.
    pub plays_next: bool,
    pub in_marked_order: bool,
    /// The marked parts of a file go into one file.
    pub joins_cuts: bool,
    pub window_size: (i32, i32),
    pub is_maximized: bool,
    pub waveform_height: i32,
}

impl Default for Choices {
    fn default() -> Self {
        Self::read(&Map::new())
    }
}

impl Choices {
    fn read(values: &Map<String, Value>) -> Self {
        let number = |key, range: std::ops::RangeInclusive<f64>| {
            let number = match values.get(key)? {
                Value::Number(number) => number.as_f64()?,
                Value::String(text) => text.parse().ok()?,
                _ => return None,
            };
            range.contains(&number).then_some(number)
        };
        let is_on = |key, default| match values.get(key) {
            Some(Value::Bool(is_on)) => *is_on,
            Some(Value::String(text)) if text == "true" => true,
            Some(Value::String(text)) if text == "false" => false,
            _ => default,
        };
        let named = |key| values.get(key).and_then(Value::as_str);

        // Raw AAC was a choice of its own once.
        let format =
            named("conversion_format").map(|name| if name == "aac" { "m4a" } else { name });
        let format = FORMATS.iter().find(|(_, name)| Some(*name) == format);
        let bitrate = named("conversion_bitrate")
            .and_then(|text| text.strip_suffix('k')?.parse().ok())
            .filter(|bitrate| BITRATES.contains(bitrate));
        let compressor = if is_on("compressor_enabled", false) {
            let intensity = number("compressor_intensity", 0.0..=1.0).unwrap_or(1.0);
            let away = |step: &usize| (COMPRESSOR_STEPS[*step] - intensity).abs();
            (1..COMPRESSOR_STEPS.len())
                .min_by(|one, other| away(one).total_cmp(&away(other)))
                .unwrap_or(0)
        } else {
            0
        };
        let model = named("noise_engine");
        let model = NOISE_MODELS
            .iter()
            .find(|(_, name, _)| Some(*name) == model);
        let (noise_model, _, full) = *model.unwrap_or(&NOISE_MODELS[0]);
        let noise_strength = if is_on("noise_reduction_enabled", false) {
            let percent = number("noise_strength", 0.0..=200.0).unwrap_or(100.0);
            strength_of(noise_model, percent / 100.0 * full)
        } else {
            0.0
        };
        let voice_only = if is_on("voice_only_enabled", false) {
            number("voice_only_sensitivity", 1.0..=5.0).unwrap_or(3.0) as u8
        } else {
            0
        };
        let gains = named("equalizer_bands").unwrap_or_default().split(',');
        let gains: Option<Vec<f64>> = gains
            .map(|gain| {
                gain.trim()
                    .parse()
                    .ok()
                    .filter(|gain: &f64| gain.is_finite())
            })
            .collect();
        let equalizer = gains
            .and_then(|gains| <[f64; EQ_BAND_COUNT]>::try_from(gains).ok())
            .unwrap_or_default()
            .map(|gain| gain.clamp(-MOST_GAIN, MOST_GAIN));
        let size =
            |key, least, default| number(key, least..=32_768.0).map_or(default, |size| size as i32);
        Self {
            format: format.map_or(Format::Mp3, |(format, _)| *format),
            bitrate: bitrate.unwrap_or(DEFAULT_BITRATE),
            bitrate_follows_channels: is_on("bitrate_per_channel", true),
            channels: match number("audio_channels", 0.0..=2.0) {
                Some(1.0) => Some(Channels::Mono),
                Some(2.0) => Some(Channels::Stereo),
                _ => None,
            },
            sample_rate: number("sample_rate", 1.0..=768_000.0).map(|rate| rate as u32),
            allow_precision_loss: is_on("allow_precision_reduction", false),
            folder: named("output_directory")
                .map(PathBuf::from)
                .filter(|folder| folder.is_absolute()),
            removes_originals: is_on("delete_originals", false),
            skips_trash: is_on("skip_trash", false),
            standard_volume: is_on("normalize_enabled", false),
            compressor,
            volume: number("conversion_volume", 0.0..=1000.0).unwrap_or(100.0) / 100.0,
            speed: number("conversion_speed", 0.1..=5.0).unwrap_or(1.0),
            noise_model,
            noise_strength,
            voice_only,
            pause_length: number("pause_length", 0.0..=60.0)
                .filter(|length| LENGTHS.contains(length))
                .unwrap_or(1.0),
            voice_sensitivity: number("voice_sensitivity", 1.0..=5.0)
                .map_or(3, |level| level.round() as u8),
            equalizer,
            plays_next: is_on("auto_advance_enabled", true),
            in_marked_order: number("cut_audio_mode", 0.0..=2.0) == Some(2.0),
            joins_cuts: number("cut_output_mode", 0.0..=1.0) == Some(1.0),
            window_size: (
                size("window_width", 320.0, 1100),
                size("window_height", 240.0, 800),
            ),
            is_maximized: is_on("window_maximized", false),
            waveform_height: size("visualizer_height", 80.0, 130),
        }
    }

    fn write(&self, values: &mut Map<String, Value>) {
        let name = FORMATS.iter().find(|(format, _)| *format == self.format);
        let folder = self.folder.as_deref().map(Path::to_string_lossy);
        let rate = self
            .sample_rate
            .map_or("original".into(), |rate| rate.to_string());
        let gains = self.equalizer.map(|gain| gain.to_string());
        for (key, value) in [
            (
                "conversion_format",
                name.map_or("mp3", |(_, name)| *name).into(),
            ),
            ("conversion_bitrate", format!("{}k", self.bitrate).into()),
            ("bitrate_per_channel", self.bitrate_follows_channels.into()),
            (
                "audio_channels",
                self.channels.map_or(0, |channels| channels as u32).into(),
            ),
            ("sample_rate", rate.into()),
            (
                "allow_precision_reduction",
                self.allow_precision_loss.into(),
            ),
            ("output_directory", folder.unwrap_or_default().into()),
            ("delete_originals", self.removes_originals.into()),
            ("skip_trash", self.skips_trash.into()),
            ("normalize_enabled", self.standard_volume.into()),
            ("compressor_enabled", (self.compressor > 0).into()),
            ("conversion_volume", (self.volume * 100.0).into()),
            ("conversion_speed", self.speed.into()),
            (
                "noise_reduction_enabled",
                (self.noise_strength > 0.0).into(),
            ),
            ("voice_only_enabled", (self.voice_only > 0).into()),
            ("pause_length", self.pause_length.into()),
            ("voice_sensitivity", self.voice_sensitivity.into()),
            ("equalizer_bands", gains.join(",").into()),
            ("auto_advance_enabled", self.plays_next.into()),
            (
                "cut_audio_mode",
                if self.in_marked_order { 2 } else { 0 }.into(),
            ),
            ("cut_output_mode", i32::from(self.joins_cuts).into()),
            ("window_width", self.window_size.0.into()),
            ("window_height", self.window_size.1.into()),
            ("window_maximized", self.is_maximized.into()),
            ("visualizer_height", self.waveform_height.into()),
        ] {
            values.insert(key.to_owned(), value);
        }
        // What is off keeps its last step, for whoever turns it on again.
        let model = NOISE_MODELS
            .iter()
            .find(|(model, ..)| *model == self.noise_model);
        if let Some((_, name, full)) = model {
            values.insert("noise_engine".to_owned(), (*name).into());
            if self.noise_strength > 0.0 {
                let percent = attenuation_of(self.noise_model, self.noise_strength) / full * 100.0;
                values.insert("noise_strength".to_owned(), percent.into());
            }
        }
        if self.voice_only > 0 {
            let sensitivity = self.voice_only.into();
            values.insert("voice_only_sensitivity".to_owned(), sensitivity);
        }
        if self.compressor > 0 {
            let intensity = COMPRESSOR_STEPS[self.compressor];
            values.insert("compressor_intensity".to_owned(), intensity.into());
        }
    }

    /// The bitrate for the format chosen, which may not have the one saved.
    #[must_use]
    pub fn usable_bitrate(&self) -> Option<u32> {
        let bitrates = self.format.bitrates();
        let is_offered = bitrates.contains(&self.bitrate);
        (!bitrates.is_empty()).then_some(if is_offered {
            self.bitrate
        } else {
            DEFAULT_BITRATE
        })
    }

    /// The sample rate for the format chosen, which may not have the one saved.
    #[must_use]
    pub fn usable_sample_rate(&self) -> Option<u32> {
        self.sample_rate
            .filter(|rate| sample_rates(self.format).contains(rate))
    }

    /// The changes to the sound; none in the original format, which takes no
    /// change. The choices stay for the next format.
    #[must_use]
    pub fn effects(&self) -> Effects {
        if self.format == Format::Original {
            return Effects::NONE;
        }
        Effects {
            compressor: Some(COMPRESSOR_STEPS[self.compressor])
                .filter(|&intensity| intensity > 0.0),
            noise: (self.noise_strength > 0.0).then(|| Noise {
                model: self.noise_model,
                strength: self.noise_strength,
                voice_only: Some(self.voice_only).filter(|&level| level > 0),
            }),
            equalizer: self.equalizer,
            volume: self.volume,
            speed: self.speed,
            standard_volume: self.standard_volume,
            ..Effects::NONE
        }
    }

    /// What Convert does to `entries`. `removes_cuts` takes the marked parts
    /// out, and `join` makes one file of all entries.
    #[must_use]
    pub fn job(&self, entries: Vec<Entry>, removes_cuts: bool, join: bool) -> Job {
        let is_encoded = self.format != Format::Original;
        Job {
            entries,
            output: Output {
                format: self.format,
                bitrate: self.usable_bitrate(),
                bitrate_follows_channels: self.bitrate_follows_channels,
                channels: self.channels.filter(|_| is_encoded),
                sample_rate: self.usable_sample_rate().filter(|_| is_encoded),
                allow_precision_loss: self.allow_precision_loss,
                folder: self.folder.clone(),
            },
            effects: self.effects(),
            cuts: Cuts {
                used_for: if removes_cuts {
                    CutUse::Remove
                } else if self.joins_cuts {
                    CutUse::Together
                } else {
                    CutUse::Separate
                },
                in_marked_order: self.in_marked_order,
            },
            join: join && is_encoded,
            originals: match (self.removes_originals, self.skips_trash) {
                (false, _) => Originals::Keep,
                (true, false) => Originals::Trash,
                (true, true) => Originals::Delete,
            },
        }
    }
}

/// The strength at which `model` takes `attenuation` dB away: the program
/// before this one saved a share of the decibels, this one goes by loudness.
fn strength_of(model: NoiseModel, attenuation: f64) -> f64 {
    let removed = |attenuation: f64| 1.0 - (-attenuation / 10.0).exp2();
    (removed(attenuation) / removed(model.max_attenuation_db())).clamp(0.0, 1.0)
}

/// The inverse of [`strength_of`].
fn attenuation_of(model: NoiseModel, strength: f64) -> f64 {
    let most = 1.0 - (-model.max_attenuation_db() / 10.0).exp2();
    -10.0 * (1.0 - strength * most).log2()
}

/// The file with the choices.
pub struct ChoicesFile {
    values: Map<String, Value>,
    document: Document,
    /// The file is there and could not be used. One that is not understood is
    /// kept under another name.
    pub was_unreadable: bool,
}

impl ChoicesFile {
    /// The choices saved at `path`, or the first ones.
    #[must_use]
    pub fn open(path: PathBuf) -> (Choices, Self) {
        let mut is_refused = false;
        let (values, mut document) = Document::load(path.clone(), |bytes| {
            let values = serde_json::from_slice::<Map<String, Value>>(bytes).ok();
            is_refused = values.is_none();
            values
        });
        let was_unreadable = document.status().phase == Phase::Failed;
        if is_refused {
            match file_io::rename(&path, path.with_extension("invalid.json")) {
                Ok(()) => document = Document::reviewed(path, None),
                Err(error) => log::warn!("the unreadable settings stay in place: {error}"),
            }
        }
        let file = Self {
            values,
            document,
            was_unreadable,
        };
        (Choices::read(&file.values), file)
    }

    /// Save `choices` in the background.
    pub fn save(&mut self, choices: &Choices) {
        choices.write(&mut self.values);
        let saved = serde_json::to_vec_pretty(&self.values)
            .map_err(std::io::Error::from)
            .and_then(|bytes| self.document.replace(bytes));
        if let Err(error) = saved {
            log::warn!("the settings were not saved: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(json: &str) -> Choices {
        Choices::read(&serde_json::from_str(json).unwrap())
    }

    /// Values as the program before this one wrote them.
    #[test]
    fn text_numbers_and_switches_are_read() {
        let choices = read(
            r#"{"conversion_format": "aac", "conversion_bitrate": "96k", "audio_channels": "1",
                "sample_rate": "44100", "normalize_enabled": "true", "compressor_enabled": "true",
                "compressor_intensity": "0.6", "cut_audio_mode": "2", "cut_output_mode": "1",
                "conversion_volume": "250", "conversion_speed": "1.5", "noise_engine": "dpdfnet",
                "noise_reduction_enabled": "true", "noise_strength": "50",
                "voice_only_enabled": true, "voice_only_sensitivity": 4,
                "equalizer_bands": "1,-2.5,0,0,0,0,0,0,0,40", "auto_advance_enabled": false,
                "pause_length": "0.5", "voice_sensitivity": 4.0,
                "delete_originals": true, "output_directory": "/music", "window_width": "900"}"#,
        );
        assert_eq!(choices.format, Format::M4a);
        assert_eq!(choices.bitrate, 96);
        assert_eq!(choices.channels, Some(Channels::Mono));
        assert_eq!(choices.sample_rate, Some(44_100));
        assert!(choices.standard_volume && choices.in_marked_order && choices.joins_cuts);
        assert_eq!(choices.compressor, 2);
        assert_eq!((choices.volume, choices.speed), (2.5, 1.5));
        assert_eq!(choices.voice_only, 4);
        assert_eq!((choices.pause_length, choices.voice_sensitivity), (0.5, 4));
        assert_eq!(choices.noise_model, NoiseModel::DpdfNet2);
        // Half of the 48 dB that were 100 %.
        assert_eq!(
            choices.noise_model.attenuation_db(choices.noise_strength),
            24.0
        );
        assert_eq!(choices.equalizer[..2], [1.0, -2.5]);
        assert_eq!(choices.equalizer[9], 12.0);
        assert!(!choices.plays_next);
        assert_eq!(choices.folder.as_deref(), Some(Path::new("/music")));
        assert_eq!(choices.window_size, (900, 800));
        assert_eq!(
            choices.job(Vec::new(), false, false).originals,
            Originals::Trash
        );
    }

    #[test]
    fn a_value_out_of_range_is_the_default() {
        let odd = r#"{"conversion_format": "exe", "conversion_bitrate": "7k", "audio_channels": 9,
            "sample_rate": "original", "compressor_enabled": 3, "output_directory": "music",
            "conversion_volume": 1001, "conversion_speed": 0, "noise_engine": "none",
            "noise_strength": "40", "pause_length": 0.7, "voice_sensitivity": 6,
            "equalizer_bands": "1,2,nan", "visualizer_height": 1,
            "window_width": "NaN", "window_height": -1, "delete_originals": "yes"}"#;
        assert_eq!(read(odd), Choices::default());
    }

    #[test]
    fn what_is_written_is_read_back() {
        let choices = Choices {
            format: Format::Opus,
            bitrate: 64,
            bitrate_follows_channels: false,
            channels: Some(Channels::Stereo),
            sample_rate: Some(48_000),
            allow_precision_loss: true,
            folder: Some("/tmp/out".into()),
            removes_originals: true,
            skips_trash: true,
            standard_volume: true,
            compressor: 1,
            volume: 0.5,
            speed: 0.25,
            noise_model: NoiseModel::DeepFilterNet3,
            noise_strength: 1.0,
            voice_only: 2,
            pause_length: 2.0,
            voice_sensitivity: 5,
            equalizer: [0.5, -12.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 3.0, 12.0],
            plays_next: false,
            in_marked_order: true,
            joins_cuts: true,
            window_size: (700, 600),
            is_maximized: true,
            waveform_height: 220,
        };
        let mut values = Map::new();
        choices.write(&mut values);
        assert_eq!(Choices::read(&values), choices);
    }

    #[test]
    fn the_original_format_takes_no_change() {
        let choices = Choices {
            format: Format::Original,
            channels: Some(Channels::Mono),
            sample_rate: Some(8000),
            standard_volume: true,
            compressor: 3,
            volume: 2.0,
            noise_strength: 1.0,
            ..Choices::default()
        };
        let job = choices.job(Vec::new(), false, true);
        assert_eq!(job.effects, Effects::NONE);
        assert_eq!((job.output.channels, job.output.sample_rate), (None, None));
        assert!(!job.join);
    }

    #[test]
    fn a_format_without_the_saved_choice_takes_a_default() {
        let mut choices = Choices {
            format: Format::Ogg,
            bitrate: 32,
            sample_rate: Some(44_100),
            ..Choices::default()
        };
        let output = choices.job(Vec::new(), false, false).output;
        assert_eq!(
            (output.bitrate, output.sample_rate),
            (Some(192), Some(44_100))
        );
        choices.format = Format::Opus;
        let output = choices.job(Vec::new(), false, false).output;
        assert_eq!((output.bitrate, output.sample_rate), (Some(32), None));
    }

    fn wait_until(done: impl Fn() -> bool) {
        let started = std::time::Instant::now();
        while !done() {
            assert!(started.elapsed().as_secs() < 10);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn saving_keeps_what_it_does_not_know() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("config.json");
        std::fs::write(
            &path,
            r#"{"noise_strength": "40", "conversion_format": "ogg"}"#,
        )
        .unwrap();
        let (mut choices, mut file) = ChoicesFile::open(path.clone());
        choices.format = Format::Flac;
        file.save(&choices);
        let saved = || -> Map<String, Value> {
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap()
        };
        wait_until(|| saved()["conversion_format"] == "flac");
        assert_eq!(saved()["noise_strength"], "40");
    }

    #[test]
    fn an_unreadable_file_is_set_aside() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("config.json");
        std::fs::write(&path, "{\"conversion_format\": ").unwrap();
        let (choices, mut file) = ChoicesFile::open(path.clone());
        assert!(file.was_unreadable);
        assert_eq!(choices, Choices::default());
        file.save(&choices);
        wait_until(|| path.exists());
        let aside = std::fs::read_to_string(folder.path().join("config.invalid.json")).unwrap();
        assert_eq!(aside, "{\"conversion_format\": ");
    }
}
