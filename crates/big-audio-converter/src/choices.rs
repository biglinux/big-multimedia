//! What the person chose, and its file.
//!
//! The file is the one the program had before this one, with its keys: a
//! number or a switch may be there as text, and what this version does not
//! know stays in it.

use std::path::{Path, PathBuf};

use big_media_convert::{
    BITRATES, Channels, CutUse, Cuts, Effects, Entry, Format, Job, Originals, Output,
};
use big_media_data::deferred::{Document, Phase};
use big_os_kit::file_io;
use serde_json::{Map, Value};

/// How far each step of Lift Quiet Parts goes; the first is off.
pub const COMPRESSOR_STEPS: [f64; 4] = [0.0, 0.35, 0.65, 1.0];
const DEFAULT_BITRATE: u32 = 192;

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
    pub in_marked_order: bool,
    /// The marked parts of a file go into one file.
    pub joins_cuts: bool,
    pub window_size: (i32, i32),
    pub is_maximized: bool,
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
            in_marked_order: number("cut_audio_mode", 0.0..=2.0) == Some(2.0),
            joins_cuts: number("cut_output_mode", 0.0..=1.0) == Some(1.0),
            window_size: (
                size("window_width", 320.0, 1100),
                size("window_height", 240.0, 800),
            ),
            is_maximized: is_on("window_maximized", false),
        }
    }

    fn write(&self, values: &mut Map<String, Value>) {
        let name = FORMATS.iter().find(|(format, _)| *format == self.format);
        let folder = self.folder.as_deref().map(Path::to_string_lossy);
        let rate = self
            .sample_rate
            .map_or("original".into(), |rate| rate.to_string());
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
            (
                "cut_audio_mode",
                if self.in_marked_order { 2 } else { 0 }.into(),
            ),
            ("cut_output_mode", i32::from(self.joins_cuts).into()),
            ("window_width", self.window_size.0.into()),
            ("window_height", self.window_size.1.into()),
            ("window_maximized", self.is_maximized.into()),
        ] {
            values.insert(key.to_owned(), value);
        }
        if self.compressor > 0 {
            // Off keeps the last step, for whoever turns it on again.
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

    /// What Convert does to `entries`. `removes_cuts` takes the marked parts
    /// out, and `join` makes one file of all entries.
    #[must_use]
    pub fn job(&self, entries: Vec<Entry>, removes_cuts: bool, join: bool) -> Job {
        // The original format takes no change; the choices stay for the next.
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
            effects: Effects {
                compressor: Some(COMPRESSOR_STEPS[self.compressor])
                    .filter(|&intensity| is_encoded && intensity > 0.0),
                standard_volume: is_encoded && self.standard_volume,
                ..Effects::NONE
            },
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
                "delete_originals": true, "output_directory": "/music", "window_width": "900"}"#,
        );
        assert_eq!(choices.format, Format::M4a);
        assert_eq!(choices.bitrate, 96);
        assert_eq!(choices.channels, Some(Channels::Mono));
        assert_eq!(choices.sample_rate, Some(44_100));
        assert!(choices.standard_volume && choices.in_marked_order && choices.joins_cuts);
        assert_eq!(choices.compressor, 2);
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
            in_marked_order: true,
            joins_cuts: true,
            window_size: (700, 600),
            is_maximized: true,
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
