//! One output file: the FFmpeg commands that make it, run and checked.
//!
//! Parts of a source are decoded from it and joined by the `concat` filter in
//! one run, so no codec adds silence at a joint and an effect hears the whole
//! edit once. Encoded sound cannot go through a filter: its parts are written
//! one by one and joined by the `concat` demuxer.

use std::cell::OnceCell;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use big_media_data::i18n::i18n;
use big_media_data::media_probe::LOCAL_INPUT_PROTOCOLS;
use big_media_data::staging::staging_prefix;
use tempfile::TempDir;

use crate::encoding::{Encoding, pcm_codec, takes_cover};
use crate::error::{Error, Result};
use crate::filters::{Chain, MEASURE, OFFLINE_DENOISER, OfflineDenoiser, standard_gain};
use crate::media::{Cut, Media, Stream};
use crate::process::{Cancel, captured, program, run};

/// Every input costs FFmpeg a demuxer and a decoder, and a run cannot open
/// thousands of them. More are joined through lossless parts.
const INPUTS_PER_RUN: usize = 256;
/// Seconds of sound that cost as much to decode as opening the file once more:
/// 2 for FLAC, 5 for AAC and 13 for MP3 by instructions, less only for Opus.
const SECONDS_PER_OPENING: f64 = 2.0;
/// The denoiser works at this rate only.
const DENOISER_RATE: &str = "48000";
/// What ffprobe decodes of an output. The first packets can hold an image, or
/// only the silence an encoder starts with.
const DECODED_PACKETS: &str = "%+#16";
/// Bytes of ffprobe's report on one output.
const REPORT_LIMIT: usize = 8 * 1024 * 1024;

/// Sound to put in an output: a source, or parts of it in order.
pub(crate) struct Piece<'a> {
    pub(crate) path: &'a Path,
    pub(crate) media: &'a Media,
    pub(crate) stream: &'a Stream,
    /// Empty for all of it.
    pub(crate) cuts: &'a [Cut],
}

impl Piece<'_> {
    /// Length of the sound, 0 when unknown.
    pub(crate) fn seconds(&self) -> f64 {
        if self.cuts.is_empty() {
            self.media.seconds(self.stream)
        } else {
            self.cuts.iter().map(|cut| cut.seconds()).sum()
        }
    }

    /// Whether to decode the source once and pick the parts from it, instead
    /// of opening it for each part.
    fn shares_decoder(&self) -> bool {
        let in_order = self.cuts.windows(2).all(|pair| {
            let [one, next] = pair else { return true };
            one.samples(self.stream.rate).1 <= next.samples(self.stream.rate).0
        });
        let Some(last) = self.cuts.last().filter(|_| self.cuts.len() > 1) else {
            return false;
        };
        let skipped = last.stop - self.seconds();
        in_order
            && self.media.starts_with(self.stream)
            && skipped <= SECONDS_PER_OPENING * self.cuts.len() as f64
    }

    fn inputs(&self) -> Vec<Input> {
        let input = |part| Input {
            path: self.path.to_owned(),
            stream: self.stream.index,
            part,
        };
        if self.cuts.is_empty() {
            vec![input(Part::All)]
        } else if self.shares_decoder() {
            let samples = self.cuts.iter().map(|cut| cut.samples(self.stream.rate));
            vec![input(Part::Picked(samples.collect()))]
        } else {
            self.cuts
                .iter()
                .map(|&cut| input(Part::Range(cut)))
                .collect()
        }
    }
}

/// One file FFmpeg opens.
struct Input {
    path: PathBuf,
    stream: u32,
    part: Part,
}

enum Part {
    All,
    Range(Cut),
    /// Ranges of samples, in order and apart.
    Picked(Vec<(u64, u64)>),
}

/// What an output is made of.
pub(crate) struct Render<'a> {
    pub(crate) cancel: &'a Cancel,
    /// In order. The first one gives the output its tags and image.
    pub(crate) pieces: &'a [Piece<'a>],
    pub(crate) chain: &'a Chain,
    pub(crate) speed: f64,
    pub(crate) standard_volume: bool,
    pub(crate) encoding: &'a Encoding,
    /// Joined files take the first one's tags, but not its title.
    pub(crate) is_joined: bool,
    /// Threads for the denoiser; `None` leaves it to the program.
    pub(crate) denoiser_threads: Option<usize>,
    pub(crate) output: &'a Path,
    /// Told the fraction done.
    pub(crate) progress: &'a dyn Fn(f64),
}

/// Where the sound of a command comes from.
enum Feed<'a> {
    Inputs(&'a [Input]),
    /// The denoiser's output, in this many channels.
    Denoised(u32),
}

/// What a command writes.
enum Target<'a> {
    /// Samples for the denoiser.
    Denoiser {
        channels: u32,
    },
    /// Floating-point samples in a file of ours.
    Samples(&'a Path),
    Nothing,
    Output,
}

impl Render<'_> {
    /// Make the output file and check that it holds what was asked for.
    /// Returns its length in seconds.
    pub(crate) fn run(&self) -> Result<f64> {
        if self.encoding.is_copy {
            self.copy()?;
        } else {
            self.encode()?;
        }
        let written = first_sound(self.output, self.cancel)?;
        let sound = written.audio(None)?;
        self.encoding.check(sound)?;
        Ok(written.seconds(sound))
    }

    fn first(&self) -> Result<&Piece<'_>> {
        self.pieces
            .first()
            .ok_or_else(|| Error::new(i18n("Select a valid local media file.")))
    }

    fn encode(&self) -> Result<()> {
        let work = OnceCell::new();
        let mut inputs: Vec<Input> = self.pieces.iter().flat_map(Piece::inputs).collect();
        if inputs.len() > INPUTS_PER_RUN {
            inputs = self.in_parts(&inputs, self.work(&work)?)?;
        }
        let feed = Feed::Inputs(&inputs);
        let chain = self.chain;
        if !self.standard_volume {
            return match &chain.denoiser {
                None => self.stage(&feed, &chain.first, &Target::Output, 0.0..1.0),
                Some(denoiser) => self.denoise(&feed, denoiser, &Target::Output, 0.0..1.0),
            }
            .map(drop);
        }
        if chain.is_slow {
            // The measure is of what goes into the file, so its result is kept.
            let samples = self.work(&work)?.join("cleaned.nut");
            let target = Target::Samples(&samples);
            let printed = match &chain.denoiser {
                None => self.stage(&feed, &chain.first, &target, 0.0..0.9)?,
                Some(denoiser) => self.denoise(&feed, denoiser, &target, 0.0..0.9)?,
            };
            let cleaned = [Input {
                path: samples,
                stream: 0,
                part: Part::All,
            }];
            let gain = standard_gain(&printed);
            self.stage(&Feed::Inputs(&cleaned), &gain, &Target::Output, 0.9..1.0)?;
        } else {
            let printed = self.stage(&feed, &chain.first, &Target::Nothing, 0.0..0.2)?;
            let mut filters = chain.first.clone();
            filters.extend(standard_gain(&printed));
            self.stage(&feed, &filters, &Target::Output, 0.2..1.0)?;
        }
        Ok(())
    }

    /// Run one FFmpeg over `feed`; the fraction done goes through `span`.
    fn stage(
        &self,
        feed: &Feed<'_>,
        filters: &[String],
        target: &Target<'_>,
        span: std::ops::Range<f64>,
    ) -> Result<Vec<u8>> {
        let command = self.command(feed, filters, target)?;
        run(self.cancel, vec![command], self.reader(span))
    }

    /// Clean `feed` with the program outside FFmpeg on the way to `target`.
    fn denoise(
        &self,
        feed: &Feed<'_>,
        denoiser: &OfflineDenoiser,
        target: &Target<'_>,
        span: std::ops::Range<f64>,
    ) -> Result<Vec<u8>> {
        let channels = self
            .encoding
            .channels
            .filter(|_| self.is_joined)
            .unwrap_or(self.first()?.stream.channels);
        let mut filters = self.chain.first.clone();
        filters.push(format!("aresample={DENOISER_RATE}"));
        let decode = self.command(feed, &filters, &Target::Denoiser { channels })?;
        let mut clean = program(OFFLINE_DENOISER)?;
        clean
            .args(["--channels", &channels.to_string()])
            .args(["--attenuation", &denoiser.attenuation]);
        if let Some(threads) = self.denoiser_threads {
            clean.args(["--threads", &threads.to_string()]);
        }
        if let Some(sensitivity) = denoiser.voice_only {
            clean.args(["--speech-only", "--voice-sensitivity"]);
            clean.arg(sensitivity.to_string());
        }
        let finish = self.command(&Feed::Denoised(channels), &self.chain.last, target)?;
        run(self.cancel, vec![decode, clean, finish], self.reader(span))
    }

    fn command(&self, feed: &Feed<'_>, filters: &[String], target: &Target<'_>) -> Result<Command> {
        let mut command = ffmpeg()?;
        let measures =
            self.standard_volume && matches!(target, Target::Nothing | Target::Samples(_));
        // The measure is printed as information.
        command.args(["-v", if measures { "info" } else { "error" }]);
        let mut filters = filters.to_vec();
        if measures {
            filters.push(MEASURE.to_owned());
        }
        let (mut graph, labels) = match feed {
            Feed::Inputs(inputs) => {
                let shape = self.shape(inputs);
                open(&mut command, inputs, shape.as_deref())
            }
            Feed::Denoised(channels) => {
                command
                    .args(["-f", "f32le", "-ar", DENOISER_RATE, "-ac"])
                    .arg(channels.to_string())
                    .args(["-i", "pipe:0"]);
                (String::new(), vec!["0:0".to_owned()])
            }
        };
        let first = self.first()?;
        let tags = match (target, feed) {
            (Target::Output, Feed::Inputs(inputs)) if opens(inputs, first.path) => Some(0),
            (Target::Output, feed) => {
                command
                    .args(LOCAL_INPUT_PROTOCOLS)
                    .arg("-i")
                    .arg(first.path);
                Some(match feed {
                    Feed::Inputs(inputs) => inputs.len(),
                    Feed::Denoised(_) => 1,
                })
            }
            _ => None,
        };
        if labels.len() > 1 {
            filters.insert(0, format!("concat=n={}:v=0:a=1", labels.len()));
        }
        let sound = match labels.as_slice() {
            [label] if filters.is_empty() && graph.is_empty() => label.clone(),
            _ => {
                if filters.is_empty() {
                    filters.push("anull".to_owned());
                }
                for label in &labels {
                    let _ = write!(graph, "[{label}]");
                }
                let _ = write!(graph, "{}[out]", filters.join(","));
                command.arg("-filter_complex").arg(graph);
                "[out]".to_owned()
            }
        };
        command.args(["-map", &sound]);
        match target {
            Target::Denoiser { channels } => {
                command.args(["-ac", &channels.to_string()]);
                command.args(["-c:a", "pcm_f32le", "-f", "f32le", "pipe:1"]);
                return Ok(command);
            }
            Target::Samples(path) => {
                command.args(["-map_metadata", "-1", "-c:a", "pcm_f32le", "-f", "nut"]);
                command.args(PROGRESS).arg(path);
            }
            Target::Nothing => {
                command.args(PROGRESS).args(["-f", "null", "-"]);
            }
            Target::Output => {
                if let Some(input) = tags {
                    self.describe(&mut command, input, first);
                }
                command.args(&self.encoding.arguments);
                command.args(PROGRESS).arg("-y").arg(self.output);
            }
        }
        Ok(command)
    }

    /// Joined sounds take the output's format before `concat`, which would
    /// fold all of them to the format of the first.
    fn shape(&self, inputs: &[Input]) -> Option<String> {
        if !self.is_joined || inputs.len() < 2 {
            return None;
        }
        let rate = self.encoding.rate?;
        let layout = if self.encoding.channels? == 1 {
            "mono"
        } else {
            "stereo"
        };
        Some(format!(
            "aformat=sample_rates={rate}:channel_layouts={layout}"
        ))
    }

    /// Take tags and image from `first`, which is input `input`.
    fn describe(&self, command: &mut Command, input: usize, first: &Piece<'_>) {
        command
            .arg("-map_metadata")
            .arg(input.to_string())
            .arg("-map_metadata:s:a:0")
            .arg(format!("{input}:s:{}", first.stream.index));
        if let Some(cover) = first
            .media
            .cover()
            .filter(|_| takes_cover(self.encoding.extension))
        {
            command
                .args(["-map", &format!("{input}:{}", cover.index)])
                .args(["-c:v", "copy", "-disposition:v:0", "attached_pic"]);
        }
        if self.is_joined {
            for option in ["-metadata", "-metadata:s:a:0"] {
                command.args([option, "title=", option, "track="]);
            }
        }
        if self.is_joined || !first.cuts.is_empty() {
            // They would keep the times they had before the edit.
            command.args(["-map_chapters", "-1"]);
        } else {
            command.args(["-map_chapters", &input.to_string()]);
        }
    }

    /// `inputs` as fewer files of ours, without loss.
    fn in_parts(&self, inputs: &[Input], work: &Path) -> Result<Vec<Input>> {
        let codec = if self.is_joined {
            "pcm_f32le"
        } else {
            pcm_codec(self.first()?.stream)?
        };
        let mut parts = Vec::new();
        for (number, chunk) in inputs.chunks(INPUTS_PER_RUN).enumerate() {
            let path = work.join(format!("part-{number}.nut"));
            let mut command = ffmpeg()?;
            command.args(["-v", "error"]);
            let shape = self.shape(chunk);
            let (mut graph, labels) = open(&mut command, chunk, shape.as_deref());
            for label in &labels {
                let _ = write!(graph, "[{label}]");
            }
            let _ = write!(graph, "concat=n={}:v=0:a=1[out]", labels.len());
            command
                .arg("-filter_complex")
                .arg(graph)
                .args(["-map", "[out]", "-map_metadata", "-1", "-c:a", codec])
                .args(["-f", "nut"])
                .args(PROGRESS)
                .arg(&path);
            run(self.cancel, vec![command], self.reader(0.0..0.0))?;
            parts.push(Input {
                path,
                stream: 0,
                part: Part::All,
            });
        }
        Ok(parts)
    }

    /// The encoded sound as it is: all of it, or its parts one after another.
    fn copy(&self) -> Result<()> {
        let first = self.first()?;
        if let [] | [_] = first.cuts {
            let inputs = first.inputs();
            let feed = Feed::Inputs(&inputs);
            return self.stage(&feed, &[], &Target::Output, 0.0..1.0).map(drop);
        }
        let work = OnceCell::new();
        let work = self.work(&work)?;
        let mut list = "ffconcat version 1.0\n".to_owned();
        let count = first.cuts.len() as f64;
        for (number, &cut) in first.cuts.iter().enumerate() {
            let name = format!("part-{number}.{}", self.encoding.extension);
            let mut command = ffmpeg()?;
            command.args(["-v", "error"]);
            let input = Input {
                path: first.path.to_owned(),
                stream: first.stream.index,
                part: Part::Range(cut),
            };
            let (_, labels) = open(&mut command, &[input], None);
            command
                .args(["-map", &labels.concat(), "-map_chapters", "-1"])
                .args(&self.encoding.arguments)
                .args(PROGRESS)
                .arg(work.join(&name));
            run(self.cancel, vec![command], self.reader(0.0..0.0))?;
            let _ = writeln!(list, "file '{name}'");
            (self.progress)(0.9 * (number + 1) as f64 / count);
        }
        let manifest = work.join("parts.ffconcat");
        std::fs::write(&manifest, list)?;
        let mut command = ffmpeg()?;
        command
            .args(["-v", "error", "-f", "concat", "-safe", "1"])
            .args(LOCAL_INPUT_PROTOCOLS)
            .arg("-i")
            .arg(&manifest)
            .args(LOCAL_INPUT_PROTOCOLS)
            .arg("-i")
            .arg(first.path)
            .args(["-map", "0:a:0"]);
        self.describe(&mut command, 1, first);
        command
            .args(&self.encoding.arguments)
            .args(PROGRESS)
            .arg("-y")
            .arg(self.output);
        run(self.cancel, vec![command], self.reader(0.9..1.0)).map(drop)
    }

    /// A folder for files of ours beside the output, where there is room for
    /// them, gone with `work`.
    fn work<'w>(&self, work: &'w OnceCell<TempDir>) -> Result<&'w Path> {
        if work.get().is_none() {
            // The output is staged in a folder of its own.
            let beside = self.output.parent().unwrap_or(Path::new("."));
            let folder = tempfile::Builder::new()
                .prefix(&staging_prefix())
                .tempdir_in(beside.parent().unwrap_or(beside))?;
            let _ = work.set(folder);
        }
        work.get()
            .map(TempDir::path)
            .ok_or_else(|| std::io::Error::other("no folder for the parts").into())
    }

    /// Reads FFmpeg's progress and tells it as a fraction within `span`.
    fn reader(&self, span: std::ops::Range<f64>) -> impl FnMut(&[u8]) -> Result<bool> + use<'_> {
        let seconds = self.pieces.iter().map(Piece::seconds).sum::<f64>() / self.speed;
        let mut rest = Vec::new();
        let mut last = -1.0;
        move |data| {
            rest.extend_from_slice(data);
            let Some(end) = rest.iter().rposition(|&byte| byte == b'\n') else {
                return Ok(false);
            };
            let reached = rest[..end]
                .rsplit(|&byte| byte == b'\n')
                .find_map(|line| line.strip_prefix(b"out_time_us="))
                .and_then(|value| std::str::from_utf8(value).ok()?.trim().parse::<f64>().ok());
            rest.drain(..=end);
            let Some(reached) = reached.filter(|&reached| reached > last) else {
                return Ok(false);
            };
            last = reached;
            if seconds > 0.0 && !span.is_empty() {
                let fraction = (reached / 1e6 / seconds).clamp(0.0, 1.0);
                (self.progress)(span.start + fraction * (span.end - span.start));
            }
            Ok(true)
        }
    }
}

const PROGRESS: [&str; 3] = ["-nostats", "-progress", "pipe:1"];

fn ffmpeg() -> Result<Command> {
    let mut command = program("ffmpeg")?;
    command.args(["-hide_banner", "-nostdin"]);
    Ok(command)
}

/// Whether the first of `inputs` is the file at `path`.
fn opens(inputs: &[Input], path: &Path) -> bool {
    inputs.first().is_some_and(|input| input.path == path)
}

/// Add `inputs` to `command`. Returns the start of its filter graph and the
/// label of each sound to join, all in the format `shape` where there is one.
fn open(command: &mut Command, inputs: &[Input], shape: Option<&str>) -> (String, Vec<String>) {
    let mut graph = String::new();
    let mut labels = Vec::with_capacity(inputs.len());
    for (number, input) in inputs.iter().enumerate() {
        if inputs.len() > 1 {
            // They run side by side: 250 parts of a FLAC file take 146 MiB
            // and 2.1 s this way, 353 MiB and 3.4 s with threads for each.
            command.args(["-threads", "1"]);
        }
        if let Part::Range(cut) = input.part {
            command.args(["-ss", &format!("{:.9}", cut.start)]);
            command.args(["-t", &format!("{:.9}", cut.seconds())]);
        }
        command
            .args(LOCAL_INPUT_PROTOCOLS)
            .arg("-i")
            .arg(&input.path);
        let source = format!("{number}:{}", input.stream);
        let first = labels.len();
        match &input.part {
            Part::All | Part::Range(_) => labels.push(source),
            Part::Picked(ranges) => pick(&mut graph, &mut labels, number, &source, ranges),
        }
        if let Some(shape) = shape {
            for (part, label) in labels[first..].iter_mut().enumerate() {
                let shaped = format!("s{number}_{part}");
                let _ = write!(graph, "[{label}]{shape}[{shaped}];");
                *label = shaped;
            }
        }
    }
    (graph, labels)
}

/// Split `source` at the ends of `ranges` and keep what is inside them.
fn pick(
    graph: &mut String,
    labels: &mut Vec<String>,
    number: usize,
    source: &str,
    ranges: &[(u64, u64)],
) {
    // `asegment` refuses a border at the first sample and two in one place.
    let mut borders = Vec::with_capacity(2 * ranges.len());
    let mut kept = Vec::with_capacity(2 * ranges.len() + 1);
    let mut from = 0;
    for &(start, stop) in ranges {
        if start > from {
            borders.push(start.to_string());
            kept.push(false);
        }
        borders.push(stop.to_string());
        kept.push(true);
        from = stop;
    }
    kept.push(false);
    let _ = write!(graph, "[{source}]asegment=samples={}", borders.join("|"));
    for part in 0..kept.len() {
        let _ = write!(graph, "[p{number}_{part}]");
    }
    for (part, is_kept) in kept.into_iter().enumerate() {
        if is_kept {
            let label = format!("k{number}_{part}");
            let _ = write!(graph, ";[p{number}_{part}]asetpts=PTS-STARTPTS[{label}]");
            labels.push(label);
        } else {
            let _ = write!(graph, ";[p{number}_{part}]anullsink");
        }
    }
    graph.push(';');
}

/// What a finished file holds, once one frame of its sound was decoded.
fn first_sound(path: &Path, cancel: &Cancel) -> Result<Media> {
    let mut command = program("ffprobe")?;
    let arguments: [OsString; 12] = [
        "-v",
        "error",
        "-print_format",
        "json",
        "-show_format",
        "-show_streams",
        "-show_frames",
        "-select_streams",
        "a:0",
        "-read_intervals",
        DECODED_PACKETS,
        "-i",
    ]
    .map(OsString::from);
    command
        .args(LOCAL_INPUT_PROTOCOLS)
        .args(arguments)
        .arg(path);
    let unreadable = |details: String| {
        Error::with_details(
            i18n("The output contains no readable audio. No file was published."),
            details,
        )
    };
    let report = captured(cancel, command, REPORT_LIMIT).map_err(|error| match error {
        Error::Cancelled => Error::Cancelled,
        Error::Failed { details, .. } => unreadable(details),
    })?;
    let report: serde_json::Value =
        serde_json::from_slice(&report).map_err(|error| unreadable(error.to_string()))?;
    let decoded = report
        .get("frames")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|frames| !frames.is_empty());
    if !decoded {
        return Err(unreadable(String::new()));
    }
    Media::read(&report)
}
