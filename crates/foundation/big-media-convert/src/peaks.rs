//! How loud the sound of a file is all along it, to draw its waveform.

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use big_media_data::media_probe::LOCAL_INPUT_PROTOCOLS;

use crate::error::Result;
use crate::media::{AudioTrack, Cut};
use crate::process::{Cancel, Printed, run};
use crate::render::{ffmpeg, later};

/// Points kept, 256 KiB of them: past this two become one.
const MOST_POINTS: usize = 1 << 17;
/// Samples of each channel in a point of a short sound.
const LEAST_BLOCK: usize = 64;
/// The loudest sample a stretch is measured against at least.
const QUIET: u16 = u16::MAX / 20;
/// How often what was read so far is told.
const TOLD_EVERY: Duration = Duration::from_millis(400);

/// The loudest sample of each stretch of a sound, on the clock of its file.
#[derive(Debug, Clone, PartialEq)]
pub struct Peaks {
    points: Vec<u16>,
    points_per_second: f64,
    seconds: f64,
    loudest: u16,
}

impl Peaks {
    /// Length of what was read.
    #[must_use]
    pub fn seconds(&self) -> f64 {
        self.seconds
    }

    /// `count` levels side by side from the second `start` to `end`, each the
    /// loudest sample of its share. 1 is the loudest of the whole sound, so
    /// that quiet speech can be seen.
    #[must_use]
    pub fn levels(&self, start: f64, end: f64, count: usize) -> Vec<f32> {
        let full = f32::from(self.loudest.max(1));
        let from = start * self.points_per_second;
        let step = (end - start) * self.points_per_second / count as f64;
        (0..count)
            .map(|place| {
                let first = (from + step * place as f64) as usize;
                let last = (from + step * (place + 1) as f64).ceil() as usize;
                let last = last.max(first + 1).min(self.points.len());
                let share = self.points.get(first..last).unwrap_or_default();
                f32::from(share.iter().copied().max().unwrap_or(0)) / full
            })
            .collect()
    }
}

/// Read the levels of `track` of the file at `path`, which is absolute. Blocks
/// until all of it is decoded; `so_far` gets what was read, now and then.
///
/// # Errors
///
/// FFmpeg cannot read the file or is not installed, or `cancel` was asked for.
pub fn peaks(
    path: &Path,
    track: &AudioTrack,
    cancel: &Cancel,
    mut so_far: impl FnMut(Peaks),
) -> Result<Peaks> {
    let stream = (&*track.stream.to_string(), track.later);
    on_clock(path, stream, track.sample_rate, |mut decode, filters| {
        // FFmpeg writes each frame by itself.
        decode
            .args(["-af", &format!("{filters},asetnsamples=16384:p=0")])
            .args(["-ac", &track.channels.to_string(), "-f", "s16le", "pipe:1"]);
        let mut collector = Collector::new(track);
        let mut told = Instant::now();
        let printed = run(cancel, vec![decode], |samples| {
            collector.add(samples);
            if told.elapsed() >= TOLD_EVERY {
                told = Instant::now();
                so_far(collector.peaks());
            }
            Ok(true)
        })?;
        Ok((collector.peaks(), printed))
    })
}

/// Read the levels of `track` of the file at `path`, which is absolute, only
/// where `part` is: their second 0 is where it starts. Blocks until it is
/// decoded. Sound quieter than a tenth of full scale stays low instead of
/// filling the height.
///
/// # Errors
///
/// FFmpeg cannot read the file or is not installed, or `cancel` was asked for.
pub fn peaks_within(path: &Path, track: &AudioTrack, part: Cut, cancel: &Cancel) -> Result<Peaks> {
    let track = AudioTrack {
        seconds: Some(part.seconds()),
        ..track.clone()
    };
    let stream = (&*track.stream.to_string(), track.later);
    let read = |mut decode: Command, filters: &str| {
        decode
            .args(["-af", filters, "-ac", &track.channels.to_string()])
            .args(["-f", "s16le", "pipe:1"]);
        let mut collector = Collector::new(&track);
        let printed = run(cancel, vec![decode], |samples| {
            collector.add(samples);
            Ok(true)
        })?;
        Ok((collector.peaks(), printed))
    };
    let mut peaks = on_clock_within(path, stream, track.sample_rate, Some(part), read)?;
    peaks.loudest = peaks.loudest.max(QUIET);
    Ok(peaks)
}

/// Give `read` FFmpeg opening `stream` of the file at `path`, and the filters
/// that bring its sound to `rate` on the clock of the file: with silence where
/// the track starts after the picture or has a gap. With the stream goes its
/// [`AudioTrack::later`].
pub(crate) fn on_clock<T>(
    path: &Path,
    stream: (&str, f64),
    rate: u32,
    read: impl FnMut(Command, &str) -> Result<(T, Printed)>,
) -> Result<T> {
    on_clock_within(path, stream, rate, None, read)
}

/// [`on_clock`], of the whole file or only `part`, on whose clock it then is.
fn on_clock_within<T>(
    path: &Path,
    (stream, begins): (&str, f64),
    rate: u32,
    part: Option<Cut>,
    mut read: impl FnMut(Command, &str) -> Result<(T, Printed)>,
) -> Result<T> {
    let mut read = |filters: String| {
        let mut command = ffmpeg()?;
        command
            // One decoder thread: audio packets are too small to share out.
            .args(["-threads", "1"])
            .args(LOCAL_INPUT_PROTOCOLS);
        let from = part.map_or(0.0, |part| part.start);
        command.args(later((begins - from).max(0.0)));
        if let Some(part) = part {
            command
                .args(["-ss", &format!("{from:.6}")])
                .args(["-t", &format!("{:.6}", part.seconds())]);
        }
        command
            .arg("-i")
            .arg(path)
            .args(["-map", &format!("0:{stream}")]);
        read(command, &filters)
    };
    let (found, printed) = read(format!("aresample={rate}:async=1:first_pts=0"))?;
    if printed.changes_format {
        // There FFmpeg put the silence of all that came before once more.
        return Ok(read(format!("aresample={rate}"))?.0);
    }
    Ok(found)
}

struct Collector {
    points: Vec<u16>,
    channels: usize,
    rate: f64,
    /// Samples of each channel in a point.
    block: usize,
    /// Samples the point being made still takes, of all channels.
    left: usize,
    loudest: u16,
    /// The first byte of a sample the pipe split.
    half: Option<u8>,
}

impl Collector {
    fn new(track: &AudioTrack) -> Self {
        let samples = track.seconds.unwrap_or(0.0) * f64::from(track.sample_rate);
        let block = ((samples / MOST_POINTS as f64).ceil() as usize).max(LEAST_BLOCK);
        let channels = track.channels.max(1) as usize;
        Self {
            points: Vec::with_capacity(MOST_POINTS),
            channels,
            rate: f64::from(track.sample_rate),
            block,
            left: block * channels,
            loudest: 0,
            half: None,
        }
    }

    fn add(&mut self, mut bytes: &[u8]) {
        if let Some(first) = self.half.take() {
            let Some((&second, rest)) = bytes.split_first() else {
                self.half = Some(first);
                return;
            };
            self.add_whole(&[[first, second]]);
            bytes = rest;
        }
        let (samples, rest) = bytes.as_chunks();
        self.add_whole(samples);
        self.half = rest.first().copied();
    }

    fn add_whole(&mut self, mut samples: &[[u8; 2]]) {
        while !samples.is_empty() {
            let (now, rest) = samples.split_at(self.left.min(samples.len()));
            self.loudest = self.loudest.max(loudest(now));
            self.left -= now.len();
            samples = rest;
            if self.left == 0 {
                self.end_point();
            }
        }
    }

    fn end_point(&mut self) {
        self.points.push(std::mem::take(&mut self.loudest));
        if self.points.len() == MOST_POINTS {
            for pair in 0..MOST_POINTS / 2 {
                self.points[pair] = self.points[2 * pair].max(self.points[2 * pair + 1]);
            }
            self.points.truncate(MOST_POINTS / 2);
            self.block *= 2;
        }
        self.left = self.block * self.channels;
    }

    /// What was read so far.
    fn peaks(&self) -> Peaks {
        let unfinished = self.block * self.channels - self.left;
        let samples = self.points.len() * self.block + unfinished / self.channels;
        let mut points = self.points.clone();
        points.extend((unfinished > 0).then_some(self.loudest));
        Peaks {
            loudest: points.iter().copied().max().unwrap_or(0),
            points,
            points_per_second: self.rate / self.block as f64,
            seconds: samples as f64 / self.rate,
        }
    }
}

/// The two ends of the range are found apart: SSE2, which every computer has,
/// compares 16-bit numbers only with their sign.
fn loudest(samples: &[[u8; 2]]) -> u16 {
    let (mut lowest, mut highest) = (0_i16, 0_i16);
    for &sample in samples {
        let sample = i16::from_le_bytes(sample);
        lowest = lowest.min(sample);
        highest = highest.max(sample);
    }
    lowest.unsigned_abs().max(highest.unsigned_abs())
}

#[cfg(test)]
#[cfg(not(miri))]
mod tests {
    use super::*;
    use crate::media::audio_tracks;

    fn track(channels: u32, seconds: Option<f64>) -> AudioTrack {
        AudioTrack {
            stream: 0,
            codec: "pcm_s16le".into(),
            sample_rate: 1000,
            channels,
            language: String::new(),
            title: String::new(),
            seconds,
            later: 0.0,
        }
    }

    /// Expected levels by hand: a point is 64 samples of each channel.
    #[test]
    fn a_point_is_the_loudest_of_every_channel_however_the_bytes_come() {
        let mut samples = vec![0_i16; 2 * 160];
        samples[3] = -300;
        samples[2 * 64] = 100;
        samples[2 * 140 + 1] = i16::MIN;
        let bytes: Vec<u8> = samples.iter().flat_map(|one| one.to_le_bytes()).collect();
        for size in [1, 3, 127, 1000] {
            let mut collector = Collector::new(&track(2, Some(0.16)));
            for chunk in bytes.chunks(size) {
                collector.add(chunk);
            }
            let peaks = collector.peaks();
            assert_eq!(peaks.points, [300, 100, 32768], "{size}");
            assert_eq!(peaks.seconds, 0.16);
        }
    }

    #[test]
    fn a_length_the_file_did_not_tell_still_fits() {
        let mut collector = Collector::new(&track(1, None));
        let count = LEAST_BLOCK * MOST_POINTS * 3;
        let loud = count - 1000;
        let silence = [0_u8; 1 << 16];
        for from in (0..count).step_by(silence.len() / 2) {
            let mut chunk = silence;
            if (from..from + silence.len() / 2).contains(&loud) {
                chunk[2 * (loud - from) + 1] = 0x40;
            }
            collector.add(&chunk);
        }
        let peaks = collector.peaks();
        assert!(peaks.points.len() < MOST_POINTS);
        assert_eq!(peaks.seconds, count as f64 / 1000.0);
        let at = peaks.points.iter().position(|&point| point > 0).unwrap();
        let shown = at as f64 / peaks.points_per_second;
        let is_near = (shown - loud as f64 / 1000.0).abs() < 1.0 / peaks.points_per_second;
        assert!(is_near, "{shown}");
    }

    #[test]
    fn levels_miss_no_point_and_end_with_the_sound() {
        let peaks = Peaks {
            points: vec![0, 10, 0, 0, 40, 0],
            points_per_second: 2.0,
            seconds: 3.0,
            loudest: 40,
        };
        assert_eq!(peaks.levels(0.0, 3.0, 2), [0.25, 1.0]);
        assert_eq!(peaks.levels(2.0, 2.5, 2), [1.0, 1.0]);
        assert_eq!(peaks.levels(0.0, 6.0, 4), [0.25, 1.0, 0.0, 0.0]);
        assert_eq!(peaks.levels(50.0, 60.0, 1), [0.0]);
    }

    /// A tone that starts one second after the picture, as recorders leave it.
    #[test]
    fn a_track_that_starts_late_is_drawn_late() {
        let folder = tempfile::tempdir().unwrap();
        for (name, codecs) in [
            ("late.mkv", ["mpeg4", "flac"]),
            ("late.ts", ["mpeg2video", "mp2"]),
        ] {
            let path = folder.path().join(name);
            let made = Command::new("ffmpeg")
                .args(["-v", "error", "-f", "lavfi", "-i", "color=s=16x16:r=25:d=3"])
                .args(["-itsoffset", "1", "-f", "lavfi"])
                .args([
                    "-i",
                    "sine=r=48000:d=2",
                    "-c:v",
                    codecs[0],
                    "-c:a",
                    codecs[1],
                ])
                .arg(&path)
                .status();
            assert!(made.unwrap().success());
            let cancel = Cancel::default();
            let track = &audio_tracks(&path, &cancel).unwrap()[0];
            let peaks = peaks(&path, track, &cancel, |_| {}).unwrap();
            assert!((peaks.seconds() - 3.0).abs() < 0.05, "{}", peaks.seconds());
            let levels = peaks.levels(0.0, 3.0, 30);
            assert!(levels[..9].iter().all(|&level| level < 0.01), "{levels:?}");
            assert!(
                levels[11..29].iter().all(|&level| level > 0.9),
                "{levels:?}"
            );

            let part = Cut {
                start: 0.5,
                stop: 1.5,
            };
            let peaks = peaks_within(&path, track, part, &cancel).unwrap();
            assert!((peaks.seconds() - 1.0).abs() < 0.05, "{}", peaks.seconds());
            let levels = peaks.levels(0.0, 1.0, 10);
            assert!(levels[..4].iter().all(|&level| level < 0.01), "{levels:?}");
            assert!(levels[6..9].iter().all(|&level| level > 0.5), "{levels:?}");
        }
    }
}
