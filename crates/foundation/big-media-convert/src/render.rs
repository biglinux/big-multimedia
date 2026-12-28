//! One output file: the FFmpeg commands that make it, run and checked.
//!
//! Parts of a source are decoded from it and joined by the `concat` filter in
//! one run, so no codec adds silence at a joint and an effect hears the whole
//! edit once. Encoded sound cannot go through a filter: its parts are written
//! one by one and joined by the `concat` demuxer.

use std::cell::{Cell, OnceCell};
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use big_media_data::i18n::i18n;
use big_media_data::media_probe::LOCAL_INPUT_PROTOCOLS;
use big_media_data::staging::staging_prefix;
use tempfile::TempDir;

use crate::added::Added;
use crate::encoding::{Covers, Encoding, cover_tag, covers, keeps_chapters, pcm_codec};
use crate::error::{Error, Result};
use crate::filters::{Chain, MEASURE, OFFLINE_DENOISER, OfflineDenoiser, invalid, standard_gain};
use crate::job::Effects;
use crate::media::{Cut, Media, Stream, ffprobe};
use crate::news::Step;
use crate::process::{Cancel, Printed, Tell, program, run_in_background};
use crate::sequence::open_own;

/// Parts joined in one run. Every input costs FFmpeg a demuxer and a decoder,
/// and every part some filters. More are joined through lossless files.
const PARTS_PER_RUN: usize = 256;
/// Seconds of sound that cost as much to decode as opening the file once more:
/// 2 for FLAC, 5 for AAC and 13 for MP3 by instructions, less only for Opus.
const SECONDS_PER_OPENING: f64 = 2.0;
/// Openings an MP4 file is worth. Each reads the index of all its packets and
/// keeps it: 13 MB for an hour of video.
const MOST_OPENINGS_OF_MP4: f64 = 32.0;
/// A lossy decoder needs the sound before a part to get the part right.
const PREROLL: f64 = 0.5;
/// Ogg tells the time at the end of a page only, so the packets where a seek
/// lands have none and would all be copied. No page lasts this long.
const OGG_PREROLL: f64 = 12.0;
/// Seconds missing from a stream that become silence: more than the millisecond
/// Matroska rounds to, less than a packet.
const LEAST_GAP: f64 = 0.01;
/// Seeks go to a multiple of 40 ms, a whole number of samples at the usual
/// rates.
const SEEKS_PER_SECOND: u32 = 25;
/// The denoiser works at this rate only.
const DENOISER_RATE: &str = "48000";
/// What ffprobe decodes of an output. The first packets can hold an image, or
/// only the silence an encoder starts with.
const DECODED_PACKETS: &str = "%+#16";
/// Tags that tell a player how much to change the volume of the sound.
const LEVEL_TAGS: [&str; 6] = [
    "REPLAYGAIN_TRACK_GAIN=",
    "REPLAYGAIN_TRACK_PEAK=",
    "REPLAYGAIN_ALBUM_GAIN=",
    "REPLAYGAIN_ALBUM_PEAK=",
    "R128_TRACK_GAIN=",
    "R128_ALBUM_GAIN=",
];

/// Sound to put in an output: a source, or parts of it in order.
pub(crate) struct Piece<'a> {
    pub(crate) path: &'a Path,
    pub(crate) media: &'a Media,
    pub(crate) stream: &'a Stream,
    /// Empty for all of it.
    pub(crate) cuts: &'a [Cut],
    /// A cut lasts as long as it says where the sound ends before it.
    pub(crate) is_filled: bool,
    /// Seconds after its own time at which `cuts` find the sound.
    pub(crate) delay: f64,
    pub(crate) own: Own,
}

/// What changes in a [`Piece`] alone, before it is joined to others.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Own {
    pub(crate) chain: Chain,
    pub(crate) standard_volume: bool,
    /// The filters after that.
    pub(crate) last: Vec<String>,
}

impl Own {
    pub(crate) fn new(effects: &Effects) -> Result<Self> {
        if effects.speed != 1.0 {
            return Err(invalid());
        }
        let mut first = effects.clone();
        let mut last = Effects::NONE;
        if first.standard_volume {
            std::mem::swap(&mut first.volume, &mut last.volume);
        }
        Ok(Self {
            chain: Chain::new(&first)?,
            standard_volume: effects.standard_volume,
            last: Chain::new(&last)?.first,
        })
    }

    /// Whether all of the sound goes through it before it can be joined.
    pub(crate) fn takes_a_pass(&self) -> bool {
        self.chain.is_slow || self.standard_volume
    }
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

    fn inputs(&self) -> Vec<Input> {
        // Only a lossless codec tells the precision of its samples.
        let preroll = if self.stream.bits > 0 { 0.0 } else { PREROLL };
        let mut inputs = self.inputs_from(self.path, self.stream.index, preroll);
        for input in &mut inputs {
            input.options = self.options();
            if let Part::Picked { from, .. } = input.part {
                input.offset = self.media.offset([self.stream.index], from);
            }
        }
        inputs
    }

    /// The parts of the sound in the stream `stream` of the file at `path`, in
    /// order; all of it when there are none. Decoding starts `preroll` seconds
    /// before a part.
    fn inputs_from(&self, path: &Path, stream: u32, preroll: f64) -> Vec<Input> {
        let rate = self.stream.rate;
        let filters = if self.own.takes_a_pass() {
            &[]
        } else {
            &*self.own.chain.first
        };
        let input = |part| Input {
            path: path.to_owned(),
            stream,
            part,
            options: &[],
            offset: 0.0,
            is_on_clock: false,
            is_filled: self.is_filled,
            filters: filters.to_vec(),
        };
        if self.cuts.is_empty() {
            return vec![input(Part::All)];
        }
        let mut apart = SECONDS_PER_OPENING;
        if self.media.format.starts_with("mov,") {
            apart = apart.max(self.media.seconds(self.stream) / MOST_OPENINGS_OF_MP4);
        }
        // Parts near each other are picked from one decoder.
        let are_near = |one: &Cut, next: &Cut| {
            one.samples(rate).1 <= next.samples(rate).0 && next.start - one.stop <= apart + preroll
        };
        let seeks = if rate.is_multiple_of(SEEKS_PER_SECOND) {
            SEEKS_PER_SECOND
        } else {
            1
        };
        let seeks = f64::from(seeks);
        self.cuts
            .chunk_by(are_near)
            .flat_map(|near| near.chunks(PARTS_PER_RUN))
            .filter_map(|near| {
                let ([first, ..], [.., last]) = (near, near) else {
                    return None;
                };
                let from = first.start - self.delay - preroll;
                let from = self.media.sought(from);
                let from = (from * seeks).floor().max(0.0) / seeks;
                let opened = ((from + self.delay) * f64::from(rate)).round() as i64;
                // The sound can begin after the first part does.
                let start = opened.min(first.samples(rate).0 as i64);
                let ranges = near.iter().map(|cut| {
                    let (begin, end) = cut.samples(rate);
                    let counted = |sample: u64| sample.saturating_add_signed(-start);
                    (counted(begin), counted(end))
                });
                Some(input(Part::Picked {
                    rate,
                    from,
                    seconds: (last.stop - self.delay - from).max(0.0),
                    late: opened.abs_diff(start),
                    ranges: ranges.collect(),
                }))
            })
            .collect()
    }

    /// What FFmpeg should know before it opens the source.
    fn options(&self) -> &'static [&'static str] {
        match self.stream.codec.as_str() {
            // FFmpeg need not look for DTS in it once more, through 5 MB.
            codec if self.media.format == "wav" && codec.starts_with("pcm_") => {
                &["-probesize", "32768"]
            }
            // Damaged sound of these decodes without an error. Others tell by
            // themselves, and the check costs FLAC half of its decoding again.
            "wavpack" | "tta" | "ape" => &["-err_detect", "crccheck"],
            // FFmpeg's own names no channel layout, which filters and AAC need.
            "speex" => &["-c:a", "libspeex"],
            _ => &[],
        }
    }
}

/// One file FFmpeg opens.
struct Input {
    path: PathBuf,
    stream: u32,
    part: Part,
    /// See [`Piece::options`].
    options: &'static [&'static str],
    /// See [`Media::offset`].
    offset: f64,
    /// Its time stamps count from the start of the source, which can come
    /// before its first sound.
    is_on_clock: bool,
    /// See [`Piece::is_filled`].
    is_filled: bool,
    /// What changes in it before it is joined to others.
    filters: Vec<String>,
}

enum Part {
    All,
    /// Ranges of samples at `rate`, in order and apart. They count from `late`
    /// samples before the second `from`, after which `seconds` are decoded.
    Picked {
        rate: u32,
        from: f64,
        seconds: f64,
        late: u64,
        ranges: Vec<(u64, u64)>,
    },
}

impl Input {
    /// All of a file of ours.
    fn ours(path: PathBuf, filters: Vec<String>) -> Self {
        Self {
            path,
            stream: 0,
            part: Part::All,
            options: &[],
            offset: 0.0,
            is_on_clock: false,
            is_filled: false,
            filters,
        }
    }

    /// Sounds it gives to join.
    fn count(&self) -> usize {
        match &self.part {
            Part::All => 1,
            Part::Picked { ranges, .. } => ranges.len(),
        }
    }
}

/// `inputs` in groups of at most [`PARTS_PER_RUN`] parts.
fn runs(inputs: &[Input]) -> Vec<&[Input]> {
    let mut runs = Vec::new();
    let mut rest = inputs;
    while !rest.is_empty() {
        let mut count = 0;
        let fitting = rest.iter().take_while(|input| {
            count += input.count();
            count <= PARTS_PER_RUN
        });
        let (run, after) = rest.split_at(fitting.count().max(1));
        runs.push(run);
        rest = after;
    }
    runs
}

/// What an output is made of.
pub(crate) struct Render<'a> {
    pub(crate) cancel: &'a Cancel,
    /// In order. The first one gives the output its tags and image.
    pub(crate) pieces: &'a [Piece<'a>],
    pub(crate) chain: &'a Chain,
    pub(crate) speed: f64,
    pub(crate) standard_volume: bool,
    /// Join the sound once all else is done to it.
    pub(crate) added: Option<&'a Added<'a>>,
    pub(crate) encoding: &'a Encoding,
    /// Joined files take the first one's tags, but not its title.
    pub(crate) is_joined: bool,
    /// Threads for the denoiser; `None` leaves it to the program.
    pub(crate) denoiser_threads: Option<usize>,
    pub(crate) output: &'a Path,
    pub(crate) tell: Tell<'a>,
    pub(crate) state: State,
}

/// What a [`Render`] gathers on its way.
#[derive(Default)]
pub(crate) struct State {
    /// A folder for files of ours, once one is needed.
    work: OnceCell<TempDir>,
    /// FFmpeg told of something it could not read.
    has_errors: Cell<bool>,
    /// The sound of a source changed its format on the way.
    changes_format: Cell<bool>,
}

/// A finished output.
pub(crate) struct Rendered {
    /// Its length.
    pub(crate) seconds: f64,
    /// Part of a source could not be read.
    pub(crate) has_errors: bool,
    /// Which of [`Media::tags`] it has.
    pub(crate) tags: BTreeSet<&'static str>,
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
    Samples {
        path: &'a Path,
        is_measured: bool,
    },
    /// Only the measure.
    Nothing,
    Output,
}

impl Render<'_> {
    /// Make the output file and check that it holds what was asked for.
    pub(crate) fn run(&self) -> Result<Rendered> {
        if self.encoding.is_copy {
            self.copy()?;
        } else {
            self.encode()?;
        }
        let written = first_sound(self.output, self.cancel)?;
        let sound = written.audio(None)?;
        self.encoding.check(sound)?;
        Ok(Rendered {
            seconds: written.seconds(sound),
            has_errors: self.state.has_errors.get(),
            tags: written.tags.into_keys().collect(),
        })
    }

    fn first(&self) -> Result<&Piece<'_>> {
        self.pieces
            .first()
            .ok_or_else(|| Error::new(i18n("Select a valid local media file.")))
    }

    fn encode(&self) -> Result<()> {
        self.encode_from(self.pieces.iter().map(Piece::inputs).collect())?;
        if self.state.changes_format.get() {
            // FFmpeg started the filters over there: parts were counted from
            // that point again, and the measure forgot what came before.
            self.encode_from(self.steady()?)?;
        }
        Ok(())
    }

    /// Encode the `inputs` of each piece.
    fn encode_from(&self, inputs: Vec<Vec<Input>>) -> Result<()> {
        let (inputs, begin) = self.changed_alone(inputs)?;
        let within = |from: f64, to: f64| {
            let of_all = |share: f64| begin + share * (1.0 - begin);
            of_all(from)..of_all(to)
        };
        let inputs = self.in_one_run("part", inputs)?;
        let feed = Feed::Inputs(&inputs);
        let chain = self.chain;
        let first = self.with_layout(&chain.first);
        if !self.standard_volume {
            return match &chain.denoiser {
                None => self.stage(&feed, &first, &Target::Output, within(0.0, 1.0)),
                Some(denoiser) => {
                    self.denoise_all(&feed, denoiser, &Target::Output, within(0.0, 1.0))
                }
            }
            .map(drop);
        }
        if chain.is_slow {
            // The measure is of what goes into the file, so its result is kept.
            let samples = self.work()?.join("cleaned.nut");
            let target = Target::Samples {
                path: &samples,
                is_measured: true,
            };
            let span = within(0.0, 0.9);
            let printed = match &chain.denoiser {
                None => self.stage(&feed, &first, &target, span)?,
                Some(denoiser) => self.denoise_all(&feed, denoiser, &target, span)?,
            };
            let gain = standard_gain(&printed.text);
            let cleaned = [Input::ours(samples, Vec::new())];
            let feed = Feed::Inputs(&cleaned);
            self.stage(&feed, &gain, &Target::Output, within(0.9, 1.0))?;
        } else {
            let printed = self.stage(&feed, &first, &Target::Nothing, within(0.0, 0.2))?;
            let mut filters = first;
            filters.extend(standard_gain(&printed.text));
            self.stage(&feed, &filters, &Target::Output, within(0.2, 1.0))?;
        }
        Ok(())
    }

    /// `inputs` once each piece that takes a pass of its own went through it,
    /// and how much of the work that was.
    fn changed_alone(&self, inputs: Vec<Vec<Input>>) -> Result<(Vec<Input>, f64)> {
        const MOST_OF_IT: f64 = 0.9;
        let all: f64 = self.pieces.iter().map(Piece::seconds).sum();
        let mut slow = 0.0;
        for piece in self.pieces.iter().filter(|it| it.own.takes_a_pass()) {
            slow += piece.seconds();
        }
        // A pass tells which part of `all` it reached.
        let share = |seconds: f64| {
            if slow > 0.0 {
                MOST_OF_IT * seconds / slow
            } else {
                0.0
            }
        };
        let (mut changed, mut done) = (Vec::new(), 0.0);
        for (number, (piece, inputs)) in self.pieces.iter().zip(inputs).enumerate() {
            if piece.own.takes_a_pass() {
                let span = share(done)..share(done + all);
                changed.push(self.pass(number, piece, inputs, span)?);
                done += piece.seconds();
            } else {
                changed.extend(inputs);
            }
        }
        Ok((changed, share(slow)))
    }

    /// The sound of `piece`, which is number `number`, with all that changes in
    /// it alone.
    fn pass(
        &self,
        number: usize,
        piece: &Piece<'_>,
        inputs: Vec<Input>,
        span: std::ops::Range<f64>,
    ) -> Result<Input> {
        let own = &piece.own;
        let inputs = self.in_one_run(&format!("alone-{number}"), inputs)?;
        let feed = Feed::Inputs(&inputs);
        let path = self.work()?.join(format!("alone-{number}.nut"));
        let target = Target::Samples {
            path: &path,
            is_measured: own.standard_volume,
        };
        let printed = match &own.chain.denoiser {
            None => self.stage(&feed, &own.chain.first, &target, span)?,
            Some(denoiser) => {
                let channels = piece.stream.channels;
                let around = (&*own.chain.first, &*own.chain.last);
                self.denoise(&feed, denoiser, channels, around, &target, span)?
            }
        };
        let mut filters = Vec::new();
        if own.standard_volume {
            filters.extend(standard_gain(&printed.text));
        }
        filters.extend_from_slice(&own.last);
        Ok(Input::ours(path, filters))
    }

    /// The pieces decoded to files of ours, each in one format throughout.
    fn steady(&self) -> Result<Vec<Vec<Input>>> {
        let mut steady = Vec::new();
        for (number, piece) in self.pieces.iter().enumerate() {
            let path = self.work()?.join(format!("steady-{number}.nut"));
            let Stream { rate, channels, .. } = *piece.stream;
            let format =
                format!("aformat=sample_fmts=flt:sample_rates={rate}:channel_layouts={channels}c");
            let mut command = ffmpeg()?;
            if !piece.cuts.is_empty() {
                command.args(later(piece.media.offset([piece.stream.index], 0.0)));
            }
            command
                .args(piece.options())
                .args(LOCAL_INPUT_PROTOCOLS)
                .arg("-i")
                .arg(piece.path)
                .args(["-map", &format!("0:{}", piece.stream.index), "-af", &format])
                .args(["-map_metadata", "-1", "-c:a", "pcm_f32le", "-f", "nut"])
                .args(PROGRESS)
                .arg(&path);
            self.ffmpeg_run(vec![command], 0.0..0.0)?;
            let inputs = piece.inputs_from(&path, 0, 0.0);
            let inputs = inputs.into_iter().map(|input| Input {
                is_on_clock: !piece.cuts.is_empty(),
                ..input
            });
            steady.push(inputs.collect());
        }
        Ok(steady)
    }

    /// `filters` ending in the channels to write, where the encoder needs them
    /// there or the measure has to hear them mixed.
    fn with_layout(&self, filters: &[String]) -> Vec<String> {
        let layouts = match self.encoding.channels {
            Some(1) if self.standard_volume => Some("mono"),
            Some(2) if self.standard_volume => Some("stereo"),
            _ => self.encoding.layouts,
        };
        let mut filters = filters.to_vec();
        filters.extend(layouts.map(|layouts| format!("aformat=channel_layouts={layouts}")));
        filters
    }

    /// Run `commands` as [`run_in_background`] does and note what FFmpeg tells of the
    /// sources.
    fn ffmpeg_run(&self, commands: Vec<Command>, span: std::ops::Range<f64>) -> Result<Printed> {
        let printed = run_in_background(self.cancel, commands, self.tell, self.reader(span))?;
        let State {
            has_errors,
            changes_format,
            ..
        } = &self.state;
        has_errors.set(has_errors.get() || printed.has_errors);
        changes_format.set(changes_format.get() || printed.changes_format);
        Ok(printed)
    }

    /// Run one FFmpeg over `feed`; the fraction done goes through `span`.
    fn stage(
        &self,
        feed: &Feed<'_>,
        filters: &[String],
        target: &Target<'_>,
        span: std::ops::Range<f64>,
    ) -> Result<Printed> {
        let command = self.command(feed, filters, target)?;
        self.ffmpeg_run(vec![command], span)
    }

    /// [`Self::denoise`] for all the pieces together.
    fn denoise_all(
        &self,
        feed: &Feed<'_>,
        denoiser: &OfflineDenoiser,
        target: &Target<'_>,
        span: std::ops::Range<f64>,
    ) -> Result<Printed> {
        let joined = self.encoding.channels.filter(|_| self.is_joined);
        let channels = joined.unwrap_or(self.first()?.stream.channels);
        let around = (&*self.chain.first, &*self.with_layout(&self.chain.last));
        self.denoise(feed, denoiser, channels, around, target, span)
    }

    /// Clean `feed` with the program outside FFmpeg on the way to `target`,
    /// between the filters `first` and `last`.
    fn denoise(
        &self,
        feed: &Feed<'_>,
        denoiser: &OfflineDenoiser,
        channels: u32,
        (first, last): (&[String], &[String]),
        target: &Target<'_>,
        span: std::ops::Range<f64>,
    ) -> Result<Printed> {
        let mut filters = first.to_vec();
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
        let finish = self.command(&Feed::Denoised(channels), last, target)?;
        self.ffmpeg_run(vec![decode, clean, finish], span)
    }

    fn command(&self, feed: &Feed<'_>, filters: &[String], target: &Target<'_>) -> Result<Command> {
        let mut command = ffmpeg()?;
        let mut filters = filters.to_vec();
        let is_measured = matches!(
            target,
            Target::Nothing
                | Target::Samples {
                    is_measured: true,
                    ..
                }
        );
        if is_measured {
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
        let opened = match feed {
            Feed::Inputs(inputs) => inputs.len(),
            Feed::Denoised(_) => 1,
        };
        let first = self.first()?;
        let tags = match (target, feed) {
            (Target::Output, Feed::Inputs(inputs)) if opens(inputs, first.path) => Some(0),
            (Target::Output, _) => {
                command
                    .args(LOCAL_INPUT_PROTOCOLS)
                    .arg("-i")
                    .arg(first.path);
                Some(opened)
            }
            _ => None,
        };
        let inputs = tags.map_or(opened, |tags| opened.max(tags + 1));
        let cover = match target {
            Target::Output => self.open_cover(&mut command, inputs, first)?,
            _ => None,
        };
        let added = self
            .added
            .filter(|_| matches!(target, Target::Output))
            .map(|added| {
                added.open(&mut command);
                added.graph(cover.map_or(inputs, |cover| cover + 1))
            });
        if labels.len() > 1 {
            filters.insert(0, format!("concat=n={}:v=0:a=1", labels.len()));
        }
        let sound = match labels.as_slice() {
            [label] if filters.is_empty() && graph.is_empty() && added.is_none() => label.clone(),
            _ => {
                if filters.is_empty() {
                    filters.push("anull".to_owned());
                }
                for label in &labels {
                    let _ = write!(graph, "[{label}]");
                }
                graph += &filters.join(",");
                if let Some(added) = added {
                    graph += "[alone];";
                    graph += &added;
                    if let Some(layouts) = self.encoding.layouts {
                        let _ = write!(graph, ",aformat=channel_layouts={layouts}");
                    }
                }
                graph += "[out]";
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
            Target::Samples { path, .. } => {
                command.args(["-map_metadata", "-1", "-c:a", "pcm_f32le", "-f", "nut"]);
                command.args(PROGRESS).arg(path);
            }
            Target::Nothing => {
                command.args(PROGRESS).args(["-f", "null", "-"]);
            }
            Target::Output => {
                if let Some(input) = tags {
                    self.describe(&mut command, input, cover, first);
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

    /// Take tags, images and chapters from `first`, which is input `input`,
    /// its cover from the input `cover` where that is a tag.
    fn describe(
        &self,
        command: &mut Command,
        input: usize,
        cover: Option<usize>,
        first: &Piece<'_>,
    ) {
        let of_sound = format!("{input}:s:{}", first.stream.index);
        command.args(["-map_metadata", &input.to_string()]);
        // Ogg keeps the tags of the file with its sound, and Matroska may. Beside
        // a picture they name the track. Those of the file come first.
        if !first.media.has_other_streams() {
            command.args(["-map_metadata", &of_sound]);
        }
        command.args(["-map_metadata:s:a:0", &of_sound]);
        if let Some(cover) = cover {
            command.args(["-map_metadata", &cover.to_string()]);
        }
        if covers(self.encoding.extension) == Covers::Streams {
            let images = first.media.images().filter(|image| image.is_common_image());
            for (number, image) in images.enumerate() {
                let index = image.index;
                command
                    .args(["-map", &format!("{input}:{index}"), "-c:v", "copy"])
                    .args([&format!("-disposition:v:{number}"), "attached_pic"])
                    .arg(format!("-map_metadata:s:v:{number}"))
                    .arg(format!("{input}:s:{index}"));
            }
        }
        let mut without = Vec::new();
        if self.is_joined {
            without.extend(["title=", "track="]);
        }
        let chain = self.chain;
        let is_same_level = *chain == Chain::default() && first.own == Own::default();
        if self.is_joined || self.standard_volume || self.added.is_some() || !is_same_level {
            without.extend(LEVEL_TAGS);
        }
        for tag in without {
            command.args(["-metadata", tag, "-metadata:s:a:0", tag]);
        }
        let has_chapters = keeps_chapters(self.encoding, self.pieces, self.speed);
        let chapters = has_chapters.then(|| input.to_string());
        command.args(["-map_chapters", chapters.as_deref().unwrap_or("-1")]);
    }

    /// `inputs`, or files of ours called after `name` with their sound, without
    /// loss, where one FFmpeg cannot open them all.
    fn in_one_run(&self, name: &str, inputs: Vec<Input>) -> Result<Vec<Input>> {
        let runs = runs(&inputs);
        if runs.len() < 2 {
            return Ok(inputs);
        }
        let codec = if self.is_joined {
            "pcm_f32le"
        } else {
            pcm_codec(self.first()?.stream)?
        };
        let mut parts = Vec::new();
        for (number, inputs) in runs.iter().enumerate() {
            let path = self.work()?.join(format!("{name}-{number}.nut"));
            let mut command = ffmpeg()?;
            let shape = self.shape(inputs);
            let (mut graph, labels) = open(&mut command, inputs, shape.as_deref());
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
            self.ffmpeg_run(vec![command], 0.0..0.0)?;
            parts.push(Input::ours(path, Vec::new()));
        }
        Ok(parts)
    }

    /// The encoded sound as it is: all of it, or its parts one after another.
    fn copy(&self) -> Result<()> {
        let first = self.first()?;
        let sound = format!("0:{}", first.stream.index);
        let is_ogg = first.media.format == "ogg";
        let preroll = |cut: &Cut| {
            if is_ogg {
                cut.start.min(OGG_PREROLL)
            } else {
                0.0
            }
        };
        let source = |cut: Option<&Cut>| {
            let mut command = ffmpeg()?;
            if let Some(cut) = cut {
                let preroll = preroll(cut);
                command.args(["-ss", &format!("{:.9}", cut.start - preroll)]);
                command.args(["-t", &format!("{:.9}", preroll + cut.seconds())]);
            }
            command
                .args(LOCAL_INPUT_PROTOCOLS)
                .arg("-i")
                .arg(first.path);
            Ok::<_, Error>(command)
        };
        if let [] | [_] = first.cuts {
            let mut command = source(first.cuts.first())?;
            let cover = self.open_cover(&mut command, 1, first)?;
            command.args(["-map", &sound]);
            self.describe(&mut command, 0, cover, first);
            if let Some(cut) = first.cuts.first().filter(|_| is_ogg) {
                command.args(["-ss", &format!("{:.9}", preroll(cut))]);
            }
            command
                .args(&self.encoding.arguments)
                .args(PROGRESS)
                .arg("-y")
                .arg(self.output);
            return self.ffmpeg_run(vec![command], 0.0..1.0).map(drop);
        }
        let work = self.work()?;
        let mut list = "ffconcat version 1.0\n".to_owned();
        let count = first.cuts.len() as f64;
        for (number, cut) in first.cuts.iter().enumerate() {
            let name = format!("part-{number}.{}", self.encoding.extension);
            let mut command = source(Some(cut))?;
            command
                .args(["-map", &sound, "-map_chapters", "-1"])
                .args(&self.encoding.arguments);
            if is_ogg {
                command.args(["-ss", &format!("{:.9}", preroll(cut))]);
                // Each part in Ogg would begin another Ogg stream in the output.
                command.args(["-f", "nut"]);
            }
            command.args(PROGRESS).arg(work.join(&name));
            self.ffmpeg_run(vec![command], 0.0..0.0)?;
            let _ = writeln!(list, "file '{name}'");
            (self.tell)(Step::at(0.9 * (number + 1) as f64 / count));
        }
        let manifest = work.join("parts.ffconcat");
        std::fs::write(&manifest, list)?;
        let mut command = ffmpeg()?;
        open_own(&mut command, &manifest);
        command
            .args(LOCAL_INPUT_PROTOCOLS)
            .arg("-i")
            .arg(first.path);
        let cover = self.open_cover(&mut command, 2, first)?;
        command.args(["-map", "0:a:0"]);
        self.describe(&mut command, 1, cover, first);
        command
            .args(&self.encoding.arguments)
            .args(PROGRESS)
            .arg("-y")
            .arg(self.output);
        self.ffmpeg_run(vec![command], 0.9..1.0).map(drop)
    }

    /// Open the cover of `first` as the input `input` of `command`, where the
    /// output has it as a tag, and say so. It is too long for an argument.
    fn open_cover(
        &self,
        command: &mut Command,
        input: usize,
        first: &Piece<'_>,
    ) -> Result<Option<usize>> {
        if covers(self.encoding.extension) != Covers::Tag {
            return Ok(None);
        }
        let Some(image) = first.media.images().find(|image| image.is_common_image()) else {
            return Ok(None);
        };
        let work = self.work()?;
        let file = work.join("cover");
        let mut copy = ffmpeg()?;
        copy.args(LOCAL_INPUT_PROTOCOLS)
            .arg("-i")
            .arg(first.path)
            .args(["-map", &format!("0:{}", image.index), "-c", "copy"])
            .args(["-frames:v", "1", "-f", "rawvideo"])
            .args(PROGRESS)
            .arg(&file);
        self.ffmpeg_run(vec![copy], 0.0..0.0)?;
        let media_type = if image.codec == "png" {
            "image/png"
        } else {
            "image/jpeg"
        };
        let tag = work.join("cover.ffmetadata");
        std::fs::write(&tag, cover_tag(&std::fs::read(&file)?, media_type)?)?;
        command.args(["-f", "ffmetadata", "-i"]).arg(&tag);
        Ok(Some(input))
    }

    /// A folder for files of ours beside the output, where there is room for
    /// them, gone with `self`.
    fn work(&self) -> Result<&Path> {
        let work = &self.state.work;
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
        advanced(move |reached, _| {
            if seconds > 0.0 && !span.is_empty() {
                let step = Step::at((reached / seconds).clamp(0.0, 1.0));
                (self.tell)(step.within(&span));
            }
        })
    }
}

/// Reads what [`PROGRESS`] makes FFmpeg write: whether it advanced, and to
/// `tell` the second of the output it reached and the pictures it encodes in
/// each second.
pub(crate) fn advanced(
    mut tell: impl FnMut(f64, Option<f64>),
) -> impl FnMut(&[u8]) -> Result<bool> {
    let mut rest = Vec::new();
    let mut last = -1.0;
    move |data| {
        rest.extend_from_slice(data);
        let Some(end) = rest.iter().rposition(|&byte| byte == b'\n') else {
            return Ok(false);
        };
        let last_of = |name: &[u8]| {
            let mut lines = rest[..end].rsplit(|&byte| byte == b'\n');
            let value = lines.find_map(|line| line.strip_prefix(name))?;
            std::str::from_utf8(value).ok()?.trim().parse::<f64>().ok()
        };
        let reached = last_of(b"out_time_us=");
        let frames = last_of(b"fps=").filter(|&frames| frames > 0.0);
        rest.drain(..=end);
        let Some(reached) = reached.filter(|&reached| reached > last) else {
            return Ok(false);
        };
        last = reached;
        tell(reached / 1e6, frames);
        Ok(true)
    }
}

pub(crate) const PROGRESS: [&str; 2] = ["-progress", "pipe:1"];

/// FFmpeg, printing what [`Printed`] and the measure are read from.
pub(crate) fn ffmpeg() -> Result<Command> {
    let mut command = program("ffmpeg")?;
    command.args(["-hide_banner", "-nostdin", "-nostats", "-v", "level+info"]);
    Ok(command)
}

/// Whether the first of `inputs` is the file at `path`.
fn opens(inputs: &[Input], path: &Path) -> bool {
    inputs.first().is_some_and(|input| input.path == path)
}

/// The options of an input that comes `seconds` later than it says, or earlier.
pub(crate) fn later(seconds: f64) -> Vec<String> {
    if seconds == 0.0 {
        Vec::new()
    } else {
        vec!["-itsoffset".to_owned(), format!("{seconds:.6}")]
    }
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
        if let Part::Picked { from, seconds, .. } = input.part {
            if from > 0.0 {
                command.args(["-ss", &format!("{from:.2}")]);
            }
            // The filter ends the last part; this only stops the reading.
            command.args(["-t", &format!("{:.3}", seconds + 0.1)]);
        }
        if input.is_on_clock {
            // Else FFmpeg takes the first sound as the start.
            command.args(["-seek_timestamp", "1"]);
        }
        command
            .args(later(input.offset))
            .args(input.options)
            .args(LOCAL_INPUT_PROTOCOLS)
            .arg("-i")
            .arg(&input.path);
        let source = format!("{number}:{}", input.stream);
        let first = labels.len();
        match &input.part {
            Part::All => labels.push(source),
            Part::Picked {
                rate, late, ranges, ..
            } => {
                let filled = ranges.last().filter(|_| input.is_filled);
                let mut on_clock = format!("[{source}]");
                if *late > 0 {
                    let _ = write!(on_clock, "asetpts=PTS+{late}/{rate}/TB,");
                }
                let _ = write!(
                    on_clock,
                    "aresample={rate}:async=1:min_hard_comp={LEAST_GAP}:first_pts=0"
                );
                if let Some((_, stop)) = filled {
                    // Where no sound comes at all, the silence has no times.
                    let _ = write!(on_clock, ",apad=whole_len={stop},asetpts=round(N/SR/TB)");
                }
                pick(&mut graph, &mut labels, number, &on_clock, ranges);
            }
        }
        let own = input.filters.iter().map(String::as_str).chain(shape);
        let own = own.collect::<Vec<_>>().join(",");
        if !own.is_empty() {
            for (part, label) in labels[first..].iter_mut().enumerate() {
                let changed = format!("s{number}_{part}");
                let _ = write!(graph, "[{label}]{own}[{changed}];");
                *label = changed;
            }
        }
    }
    (graph, labels)
}

/// Split the sound that leaves the filters `on_clock` at the ends of `ranges`
/// and keep what is inside them. Those put it on the clock of the file, with
/// silence where the stream starts late or has a gap, so that a sample's number
/// is its time.
fn pick(
    graph: &mut String,
    labels: &mut Vec<String>,
    number: usize,
    on_clock: &str,
    ranges: &[(u64, u64)],
) {
    if let [(start, stop)] = ranges {
        let _ = write!(
            graph,
            "{on_clock},atrim=start_sample={start}:end_sample={stop},asetpts=PTS-STARTPTS[k{number}];"
        );
        labels.push(format!("k{number}"));
        return;
    }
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
    let _ = write!(graph, "{on_clock},asegment=samples={}", borders.join("|"));
    for part in 0..kept.len() {
        let _ = write!(graph, "[p{number}_{part}]");
    }
    for (part, is_kept) in kept.into_iter().enumerate() {
        let label = format!("k{number}_{part}");
        // What is dropped goes on empty: `asegment` stops at an output nobody
        // reads from, and FFmpeg aborts when the input ends there.
        let filter = if is_kept {
            "asetpts=PTS-STARTPTS"
        } else {
            "aselect=0"
        };
        let _ = write!(graph, ";[p{number}_{part}]{filter}[{label}]");
        labels.push(label);
    }
    graph.push(';');
}

/// What a finished file holds, once one frame of its sound was decoded.
fn first_sound(path: &Path, cancel: &Cancel) -> Result<Media> {
    let first_packets = [
        "-show_frames",
        "-select_streams",
        "a:0",
        "-read_intervals",
        DECODED_PACKETS,
    ];
    let unreadable = |details: String| {
        Error::with_details(
            i18n("The output contains no readable audio. No file was published."),
            details,
        )
    };
    let report = ffprobe(path, &first_packets, cancel).map_err(|error| match error {
        Error::Cancelled => error,
        Error::Failed { details, .. } => unreadable(details),
    })?;
    let decoded = report
        .get("frames")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|frames| !frames.is_empty());
    if !decoded {
        return Err(unreadable(String::new()));
    }
    Media::read(&report)
}
