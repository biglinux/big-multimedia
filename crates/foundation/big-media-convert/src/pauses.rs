//! Where a recording has speech, and the pauses in it.
//!
//! Background noise fills the pauses of a recording. DPDFNet takes it away and
//! silences what its voice detector does not hear as speech, so that a level
//! set from the loudness of the speech tells one from the other.

use std::path::Path;

use big_audio_effects::noise_reduction::NoiseModel;
use big_media_data::i18n::i18n;

use crate::error::{Error, Result};
use crate::filters::OFFLINE_DENOISER;
use crate::media::{Cut, Media};
use crate::peaks::on_clock;
use crate::process::{Cancel, installed, program, run};

/// The one the denoiser takes, in Hz.
const RATE: u32 = 48_000;
/// Samples in a level, 10 ms of them.
const BLOCK: usize = 480;
const BLOCKS_PER_SECOND: f64 = 100.0;
/// Blocks of each pause kept beside speech, so that words do not collide.
const KEPT_BLOCKS: usize = 15;
/// The bits of the first `f32` that is no finite number.
const INFINITE: u32 = f32::INFINITY.to_bits();
/// What a `dpdfnet-enhance` older than an option says of it: its usage, or the
/// option by name.
const TOO_OLD: [&str; 3] = [
    "dpdfnet-enhance: usage",
    "--speech-only",
    "--voice-sensitivity",
];

/// Whether the program [`find_speech`] hears voices with is installed.
#[must_use]
pub fn can_find_speech() -> bool {
    installed(OFFLINE_DENOISER)
}

/// How loud the speech of a recording is all along it.
#[derive(Debug, Clone, PartialEq)]
pub struct Speech {
    /// The loudest sample of each block, 1 being full scale.
    levels: Vec<f32>,
    seconds: f64,
}

impl Speech {
    /// The pauses of `least` seconds or more, without what of each is kept
    /// beside the speech.
    ///
    /// Silence is 35 dB under the loud end of the speech, within bounds: a
    /// quiet recording has a floor too, and a loud one keeps its soft words.
    #[must_use]
    pub fn pauses(&self, least: f64) -> Vec<Cut> {
        let Some(last) = self.levels.len().checked_sub(1) else {
            return Vec::new();
        };
        let amplitude = |decibels: f32| 10_f32.powf(decibels / 20.0);
        let loud = (0.95 * last as f64) as usize;
        let mut ordered = self.levels.clone();
        let (_, &mut loud, _) = ordered.select_nth_unstable_by(loud, f32::total_cmp);
        let threshold = (loud * amplitude(-35.0)).clamp(amplitude(-65.0), amplitude(-40.0));

        let mut pauses = Vec::new();
        let mut from = 0;
        for run in self
            .levels
            .chunk_by(|one, next| (*one < threshold) == (*next < threshold))
        {
            let end = from + run.len();
            if run[0] < threshold && run.len() as f64 >= least * BLOCKS_PER_SECOND {
                let is_first = from == 0;
                let is_last = end > last;
                let start = if is_first { 0 } else { from + KEPT_BLOCKS };
                let stop = if is_last {
                    self.seconds
                } else {
                    end.saturating_sub(KEPT_BLOCKS) as f64 / BLOCKS_PER_SECOND
                };
                let start = start as f64 / BLOCKS_PER_SECOND;
                if start < stop {
                    pauses.push(Cut { start, stop });
                }
            }
            from = end;
        }
        pauses
    }

    /// Length of the recording, for [`between`](crate::between) to tell what
    /// is left without its pauses.
    #[must_use]
    pub fn seconds(&self) -> f64 {
        self.seconds
    }
}

/// Listen for speech in a sound of the file at `path`, which is absolute:
/// `stream` is FFmpeg's name of it, as `1` or `a:0`. `sensitivity` goes from 1,
/// which keeps the faintest voice, to 5, only a clear one. `on_progress` gets
/// how many seconds were heard. Blocks until the end, about a minute for each
/// hour of sound.
///
/// # Errors
///
/// [`can_find_speech`] is false or the program is too old, FFmpeg cannot read
/// the file, or `cancel` was asked for.
pub fn find_speech(
    path: &Path,
    stream: &str,
    sensitivity: u8,
    cancel: &Cancel,
    mut on_progress: impl FnMut(f64),
) -> Result<Speech> {
    if !can_find_speech() {
        let package = NoiseModel::DpdfNet2.package();
        let message = i18n("Unavailable: install {package}").replace("{package}", package);
        return Err(Error::new(message));
    }
    let later = Media::probe(path, cancel)?.later(stream);
    on_clock(path, (stream, later), RATE, |mut decode, filters| {
        decode.args(["-af", filters, "-ac", "1"]).args([
            "-c:a",
            "pcm_f32le",
            "-f",
            "f32le",
            "pipe:1",
        ]);
        let mut clean = program(OFFLINE_DENOISER)?;
        let attenuation = NoiseModel::DpdfNet2.attenuation_control(1.0);
        clean
            .args(["--channels", "1", "--attenuation", &attenuation])
            .args(["--speech-only", "--voice-sensitivity"])
            .arg(sensitivity.to_string());
        let mut collector = Collector::default();
        let printed = run(cancel, vec![decode, clean], |samples| {
            collector.add(samples);
            on_progress(collector.seconds());
            Ok(true)
        })
        .map_err(explained)?;
        Ok((collector.speech()?, printed))
    })
}

/// `error` in the words of who looks for speech, not of a conversion.
fn explained(error: Error) -> Error {
    match error {
        Error::Cancelled => error,
        Error::Failed { details, .. } if TOO_OLD.iter().any(|text| details.contains(text)) => {
            let message = i18n("Update the {package} package and try again.")
                .replace("{package}", NoiseModel::DpdfNet2.package());
            Error::with_details(message, details)
        }
        Error::Failed { details, .. } => Error::with_details(unheard(), details),
    }
}

fn unheard() -> String {
    i18n("The sound of this file could not be analyzed.")
}

/// Takes the samples as the pipe cuts them.
#[derive(Default)]
struct Collector {
    /// As bits, which order numbers of one sign as the numbers do.
    levels: Vec<u32>,
    /// Samples in the block being made, and the loudest of them.
    taken: usize,
    loudest: u32,
    /// The bytes of a sample the pipe split.
    split: Vec<u8>,
}

impl Collector {
    fn add(&mut self, mut bytes: &[u8]) {
        if !self.split.is_empty() {
            let missing = (size_of::<f32>() - self.split.len()).min(bytes.len());
            let (rest, after) = bytes.split_at(missing);
            self.split.extend_from_slice(rest);
            bytes = after;
            if let Ok(sample) = <[u8; 4]>::try_from(self.split.as_slice()) {
                self.add_whole(&[sample]);
                self.split.clear();
            }
        }
        let (samples, rest) = bytes.as_chunks();
        self.add_whole(samples);
        self.split.extend_from_slice(rest);
    }

    fn add_whole(&mut self, mut samples: &[[u8; 4]]) {
        while !samples.is_empty() {
            let (now, rest) = samples.split_at((BLOCK - self.taken).min(samples.len()));
            self.loudest = self.loudest.max(loudest(now));
            self.taken += now.len();
            samples = rest;
            if self.taken == BLOCK {
                self.levels.push(self.loudest);
                (self.taken, self.loudest) = (0, 0);
            }
        }
    }

    fn seconds(&self) -> f64 {
        (self.levels.len() * BLOCK + self.taken) as f64 / f64::from(RATE)
    }

    fn speech(mut self) -> Result<Speech> {
        let seconds = self.seconds();
        if self.taken > 0 {
            self.levels.push(self.loudest);
        }
        if self.levels.iter().any(|&level| level >= INFINITE) {
            return Err(Error::new(unheard()));
        }
        Ok(Speech {
            levels: self.levels.into_iter().map(f32::from_bits).collect(),
            seconds,
        })
    }
}

/// The bits of the loudest sample. Compared as signed numbers, which the
/// compiler does several at a time on every computer.
fn loudest(samples: &[[u8; 4]]) -> u32 {
    let without_sign = |sample: &[u8; 4]| (u32::from_le_bytes(*sample) & !(1 << 31)).cast_signed();
    samples
        .iter()
        .map(without_sign)
        .fold(0, i32::max)
        .cast_unsigned()
}

#[cfg(test)]
#[cfg(not(miri))]
mod tests {
    use super::*;

    /// Runs of blocks at a level in dBFS.
    fn speech(runs: &[(f32, usize)]) -> Speech {
        let levels: Vec<f32> = runs
            .iter()
            .flat_map(|&(level, count)| std::iter::repeat_n(10_f32.powf(level / 20.0), count))
            .collect();
        Speech {
            seconds: levels.len() as f64 / BLOCKS_PER_SECOND,
            levels,
        }
    }

    fn pauses(runs: &[(f32, usize)], least: f64) -> Vec<(f64, f64)> {
        let pauses = speech(runs).pauses(least);
        pauses.iter().map(|cut| (cut.start, cut.stop)).collect()
    }

    /// Expected as the Python converter finds them in the same levels.
    #[test]
    fn pauses_are_found_where_the_converter_before_found_them() {
        let edges = [
            (-80.0, 100),
            (-6.0, 200),
            (-70.0, 150),
            (-6.0, 200),
            (-80.0, 100),
        ];
        let expected = [(0.0, 0.85), (3.15, 4.35), (6.65, 7.5)];
        assert_eq!(pauses(&edges, 0.5), expected);
        assert_eq!(pauses(&[], 0.5), []);
        assert_eq!(pauses(&[(-80.0, 300)], 0.5), [(0.0, 3.0)]);
        assert_eq!(pauses(&[(f32::NEG_INFINITY, 200)], 0.5), [(0.0, 2.0)]);
        assert_eq!(pauses(&[(-6.0, 300)], 0.5), []);
        let around = |count| [(-6.0, 100), (-70.0, count), (-6.0, 100)];
        assert_eq!(pauses(&around(49), 0.5), []);
        assert_eq!(pauses(&around(50), 0.5), [(1.15, 1.35)]);
        assert_eq!(pauses(&around(199), 2.0), []);
    }

    #[test]
    fn silence_goes_by_the_loudness_of_the_speech_within_bounds() {
        let around = |speech: f32, pause: f32| {
            pauses(&[(speech, 200), (pause, 100), (speech, 200)], 0.5).len()
        };
        for (speech, pause, count) in [
            (-20.0, -54.0, 0),
            (-20.0, -56.0, 1),
            // A quiet recording.
            (-40.0, -60.0, 0),
            (-40.0, -70.0, 1),
            // A loud one.
            (0.0, -38.0, 0),
            (0.0, -41.0, 1),
        ] {
            assert_eq!(around(speech, pause), count, "{speech} {pause}");
        }
    }

    #[test]
    fn levels_are_the_same_however_the_bytes_come() {
        let mut samples = vec![0.25_f32; 2 * BLOCK + 240];
        samples[7] = -0.75;
        samples[BLOCK] = 0.5;
        let bytes: Vec<u8> = samples.iter().flat_map(|one| one.to_le_bytes()).collect();
        for size in [1, 3, 1000, bytes.len()] {
            let mut collector = Collector::default();
            for chunk in bytes.chunks(size) {
                collector.add(chunk);
            }
            let speech = collector.speech().unwrap();
            assert_eq!(speech.levels, [0.75, 0.5, 0.25], "{size}");
            assert_eq!(speech.seconds, 0.025);
        }
    }

    #[test]
    fn what_is_no_number_is_no_speech() {
        for sample in [f32::NAN, -f32::NAN, f32::INFINITY] {
            let mut collector = Collector::default();
            collector.add(&sample.to_le_bytes());
            assert!(collector.speech().is_err(), "{sample}");
        }
    }

    #[test]
    fn a_program_too_old_is_told_from_a_file_that_cannot_be_read() {
        let told = |details: &str| {
            let error = Error::with_details(String::new(), details.to_owned());
            explained(error).to_string()
        };
        let usage = told("dpdfnet-enhance: usage: dpdfnet-enhance [--channels N]");
        assert!(usage.contains("dpdfnet-native"), "{usage}");
        assert_eq!(told("unknown option --voice-sensitivity"), usage);
        let unread = told("x.mkv: Invalid data found");
        assert!(!unread.contains("x.mkv") && unread != usage, "{unread}");
        assert_eq!(explained(Error::Cancelled), Error::Cancelled);
    }
}
