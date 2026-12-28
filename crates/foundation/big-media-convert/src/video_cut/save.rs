//! The pieces of a cut video, written, joined and checked.
//!
//! Every piece starts at zero and is decoded the same time ahead of being
//! shown, so the pieces follow each other without a time changed.

use std::fs::File;
use std::os::unix::fs::FileExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use big_media_data::i18n::i18n;
use big_media_data::media_probe::LOCAL_INPUT_PROTOCOLS;
use serde_json::Value;

use super::look::INTERLEAVING;
use super::{
    Codec, Copied, Encoded, Pieces, SoundPieces, Source, Span, Stretch, Track, VideoCut, open,
    parameters,
};
use crate::error::{Error, Result};
use crate::media::{ffprobe, number};
use crate::news::Step;
use crate::process::{Cancel, Printed, Tell, level, run, run_in_background};
use crate::render::{PROGRESS, advanced, ffmpeg};
use crate::sequence::Sequence;

/// How much longer a second takes to encode than to copy, for the progress.
pub(super) const ENCODING_WEIGHT: f64 = 20.0;
/// Close to the source to the eye.
const QUALITY: &str = "16";
/// Seconds decoded on either side of a joint.
const BESIDE_JOINT: f64 = 0.5;

/// A [`VideoCut::save`] on its way.
pub(super) struct Saving<'a> {
    pub(super) cut: &'a VideoCut,
    pub(super) cancel: &'a Cancel,
    pub(super) tell: Tell<'a>,
    pub(super) folder: &'a Path,
    pub(super) work: f64,
    pub(super) done: f64,
    pub(super) pictures: Sequence,
    /// Seconds of the output where two pieces meet.
    pub(super) joints: Vec<f64>,
}

impl Saving<'_> {
    /// Run `command`, which writes `seconds` that weigh `weight` each.
    fn run(&mut self, mut command: Command, seconds: f64, weight: f64) -> Result<Printed> {
        command.current_dir(self.folder);
        let (done, work, tell) = (self.done, self.work, self.tell);
        let on_output = advanced(move |reached, _| {
            let done = done + reached.clamp(0.0, seconds) * weight;
            tell(Step::at(done / work));
        });
        let printed = run_in_background(self.cancel, vec![command], tell, on_output)?;
        self.done += seconds * weight;
        if printed.has_errors || tells_of_times(&printed.text) {
            return Err(cannot_join(&printed.text));
        }
        Ok(printed)
    }

    /// The delay between decoding and showing that every piece gets, so that
    /// the times of decoding go on rising where they meet.
    fn delay(&self) -> i64 {
        let copied = self.cut.stretches.iter().filter_map(|one| one.copied);
        copied.map(Copied::delay).max().unwrap_or(0)
    }

    pub(super) fn pieces(&mut self) -> Result<()> {
        let cut = self.cut;
        let delay = self.delay();
        let mut shown = 0.0;
        for (number, stretch) in cut.stretches.iter().enumerate() {
            self.copy(number, stretch, delay)?;
            let copied = stretch.copied.map(|copied| (copied.span, None));
            let encoded = |one: Option<Encoded>| one.map(|one| (one.span, Some(one)));
            let pieces = [
                (encoded(stretch.head), "head"),
                (copied, "copied"),
                (encoded(stretch.tail), "tail"),
            ];
            for (piece, kind) in pieces {
                let Some((span, encoded)) = piece else {
                    continue;
                };
                let name = format!("{kind}-{number}.{}", cut.source.codec.container());
                let seconds = cut.lasts(span);
                if let Some(encoded) = encoded {
                    self.encode(encoded, &name, delay)?;
                }
                if shown > 0.0 {
                    self.joints.push(shown);
                }
                self.pictures.add(name, seconds);
                shown += seconds;
            }
        }
        let pieces: Vec<_> = self.written().collect();
        if cut.source.codec == Codec::H264 && pieces.len() > 1 && !parameters::share(&pieces)? {
            return Err(cannot_join(b"no parameter sets"));
        }
        Ok(())
    }

    /// The files with the pieces of the picture.
    fn written(&self) -> impl Iterator<Item = PathBuf> {
        self.pictures.names().map(|name| self.folder.join(name))
    }

    /// Copy the frames and the sounds of `stretch`, read from the source once.
    fn copy(&mut self, number: usize, stretch: &Stretch, delay: i64) -> Result<()> {
        let cut = self.cut;
        let picture = &cut.source.picture;
        let Some(whole) = stretch.span() else {
            return Ok(());
        };
        let mut from = picture.base.seconds(whole.from);
        let mut to = picture.base.seconds(whole.to);
        for (track, sound) in cut.source.sounds.iter().zip(&stretch.sounds) {
            if let Some((span, _)) = sound {
                from = from.min(track.base.seconds(span.from));
                to = to.max(track.base.seconds(span.to));
            }
        }
        let mut command = ffmpeg()?;
        open(
            &mut command,
            &cut.path,
            &cut.source,
            from,
            to - from + INTERLEAVING,
        );
        let mut has_output = false;
        let mut piece = |track: &Track, span: Span, before: &str, decoded: &str, name: &str| {
            let Span { from, to } = span;
            if track.index == picture.index {
                command.args(cut.source.codec.name());
            }
            command
                .args(["-map", &format!("0:{}", track.index), "-c", "copy"])
                .args(["-copyinkf", "-copypriorss", "1", "-map_metadata", "-1"])
                .args(["-map_chapters", "-1", "-bsf"])
                .arg(format!(
                    "noise=drop='lt(pts,{from})+gte(pts,{to})',{before}\
                     setts=pts=PTS-({from}):dts={decoded}"
                ))
                .args(["-strict", "-2"])
                .args(if has_output { &[][..] } else { &PROGRESS })
                .arg(name);
            has_output = true;
        };
        if let Some(copied) = stretch.copied {
            let name = format!("copied-{number}.{}", cut.source.codec.container());
            let filter = cut.source.codec.filter();
            piece(picture, copied.span, filter, &copied.decoding(delay), &name);
        }
        let sounds = || cut.source.sounds.iter().zip(&stretch.sounds).enumerate();
        for (sound, (track, copied)) in sounds() {
            if let Some((span, _)) = copied
                && track.samples.is_none()
            {
                let decoded = format!("DTS-({})", span.from);
                piece(
                    track,
                    *span,
                    "",
                    &decoded,
                    &sound_piece(track, sound, number),
                );
            }
        }
        for (sound, (track, copied)) in sounds() {
            if let (Some((span, _)), Some(codec)) = (copied, &track.samples) {
                let [from, to] = [span.from, span.to].map(|ticks| track.base.seconds(ticks));
                command
                    .args(["-map", &format!("0:{}", track.index), "-c", codec, "-af"])
                    .arg(format!(
                        "atrim=start={from:.9}:end={to:.9},asetpts=PTS-STARTPTS"
                    ))
                    .args(["-map_metadata", "-1", "-map_chapters", "-1"])
                    .args(if has_output { &[][..] } else { &PROGRESS })
                    .arg(sound_piece(track, sound, number));
                has_output = true;
            }
        }
        if !has_output {
            return Ok(());
        }
        self.run(command, to - from, 1.0)?;
        if stretch.copied.is_some() && cut.source.codec == Codec::Hevc {
            break_link(
                &self.folder.join(format!("copied-{number}.mp4")),
                self.cancel,
            )?;
        }
        Ok(())
    }

    /// Encode the frames of `encoded` like the source, each decoded `delay` before
    /// it is shown.
    fn encode(&mut self, encoded: Encoded, name: &str, delay: i64) -> Result<()> {
        let cut = self.cut;
        let Source { picture, codec, .. } = &cut.source;
        let Encoded { span, key, frames } = encoded;
        let Span { from, to } = span;
        let start = picture.base.seconds(key);
        let mut command = ffmpeg()?;
        command
            .arg(format!("-bsf:{}", picture.index))
            .arg(format!("noise=drop='lt(pts,{key})'"));
        open(
            &mut command,
            &cut.path,
            &cut.source,
            start,
            picture.base.seconds(to) - start,
        );
        command
            .args(["-map", &format!("0:{}", picture.index), "-vf"])
            .arg(format!("trim=start_pts={from}:end_pts={to}"))
            .args(["-fps_mode", "passthrough", "-enc_time_base", "demux"])
            .arg("-c:v")
            .args(codec.encoder().unwrap_or_default())
            // Without them frames are decoded in the order they are shown, which
            // leaves their decoding times free to be set.
            .args(["-bf", "0", "-preset", "fast", "-crf", QUALITY])
            .args(["-pix_fmt", &cut.source.pixels])
            .args(["-map_metadata", "-1", "-map_chapters", "-1", "-bsf:v"])
            .arg(format!(
                "dump_extra=freq=keyframe,setts=pts=PTS-({from}):dts=PTS-({from})-{delay}"
            ))
            .args(PROGRESS)
            .arg(name);
        self.run(command, cut.lasts(span), ENCODING_WEIGHT)?;
        self.expect(frames, &self.folder.join(name))
    }

    /// Write FFmpeg's list `name` of `files`.
    fn list(&self, name: &str, files: &Sequence) -> Result<PathBuf> {
        let path = self.folder.join(format!("{name}.ffconcat"));
        files.write(&path)?;
        Ok(path)
    }

    /// Write FFmpeg's lists of the pieces.
    pub(super) fn lists(&self) -> Result<Pieces> {
        let cut = self.cut;
        let mut sounds = Vec::new();
        for (sound, track) in cut.source.sounds.iter().enumerate() {
            let copied: Vec<_> = cut
                .stretches
                .iter()
                .enumerate()
                .filter_map(|(number, one)| Some((number, (*one.sounds.get(sound)?)?)))
                .collect();
            let Some(&(_, (_, begins))) = copied.first() else {
                continue;
            };
            let mut files = Sequence::default();
            for (place, &(number, (span, from))) in copied.iter().enumerate() {
                let own = track.base.seconds(span.to - span.from);
                let next = copied.get(place + 1).map(|(_, (_, next))| next - from);
                files.add(sound_piece(track, sound, number), next.unwrap_or(own));
            }
            sounds.push(SoundPieces {
                stream: track.index,
                list: self.list(&format!("pieces-{sound}"), &files)?,
                begins,
            });
        }
        Ok(Pieces {
            picture: self.list("picture", &self.pictures)?,
            pictures: self.pictures.clone(),
            sounds,
        })
    }

    /// Join the pieces into `output`, described as the source is.
    pub(super) fn join(&mut self, output: &Path) -> Result<()> {
        let cut = self.cut;
        let Pieces {
            picture, sounds, ..
        } = self.lists()?;
        let mut command = ffmpeg()?;
        let open = |command: &mut Command, list: &Path| {
            command
                .args(["-f", "concat", "-safe", "1"])
                .args(LOCAL_INPUT_PROTOCOLS)
                .arg("-i")
                .arg(list);
        };
        open(&mut command, &picture);
        let mut streams = vec![cut.source.picture.index];
        for sound in &sounds {
            command.args(["-itsoffset", &format!("{:.6}", sound.begins)]);
            open(&mut command, &sound.list);
            streams.push(sound.stream);
        }
        let source = streams.len();
        command
            .args(LOCAL_INPUT_PROTOCOLS)
            .arg("-i")
            .arg(&cut.path)
            .args(["-map_chapters", "-1", "-map_metadata", &source.to_string()]);
        for (place, index) in streams.iter().enumerate() {
            command
                .args(["-map", &format!("{place}:0")])
                .arg(format!("-map_metadata:s:{place}"))
                .arg(format!("{source}:s:{index}"));
        }
        if matches!(cut.source.extension, "mp4" | "mov") {
            command.args(cut.source.codec.name());
        }
        command
            .args(["-c", "copy", "-strict", "-2"])
            .args(PROGRESS)
            .arg("-y")
            .arg(output);
        let seconds = cut.parts().iter().map(|part| part.seconds()).sum();
        self.run(command, seconds, 1.0).map(drop)
    }

    fn frames(&self, path: &Path) -> Result<u64> {
        let counting = ["-count_packets", "-select_streams", "v:0"];
        let report = ffprobe(path, &counting, self.cancel)?;
        let stream = report.pointer("/streams/0").unwrap_or(&Value::Null);
        Ok(number(stream, "nb_read_packets").unwrap_or(0))
    }

    /// Refuse the file at `path` unless it has `frames`.
    fn expect(&self, frames: u64, path: &Path) -> Result<()> {
        let found = self.frames(path)?;
        if found == frames {
            return Ok(());
        }
        Err(cannot_join(
            format!("{found} of {frames} frames").as_bytes(),
        ))
    }

    /// Whether `output` has every frame of the pieces and decodes where they
    /// meet.
    pub(super) fn check(&self, output: &Path) -> Result<()> {
        let mut frames = 0;
        for piece in self.written() {
            frames += self.frames(&piece)?;
        }
        self.expect(frames, output)?;
        for joint in &self.joints {
            self.decode(&[], output, (joint - BESIDE_JOINT).max(0.0))?;
        }
        Ok(())
    }

    /// Refuse the pieces unless they decode where they meet.
    pub(super) fn check_joints(&self) -> Result<()> {
        for joint in &self.joints {
            let from = (joint - BESIDE_JOINT).max(0.0);
            let (files, begins) = self.pictures.since(from);
            let list = self.list("joint", &files)?;
            self.decode(&["-f", "concat"], &list, from - begins)?;
        }
        Ok(())
    }

    /// Refuse the file at `path`, opened with `options`, unless it decodes around
    /// the joint that comes soon after `from`.
    fn decode(&self, options: &[&str], path: &Path, from: f64) -> Result<()> {
        let mut command = ffmpeg()?;
        command
            .args(options)
            .args(["-ss", &format!("{from:.6}")])
            .args(["-t", &format!("{:.6}", 2.0 * BESIDE_JOINT)])
            .args(LOCAL_INPUT_PROTOCOLS)
            .arg("-i")
            .arg(path)
            .args(["-map", "0:v:0", "-f", "null"])
            .args(PROGRESS)
            .arg("-");
        let printed = run(self.cancel, vec![command], advanced(|_, _| {}))?;
        if printed.has_errors {
            return Err(cannot_join(&printed.text));
        }
        Ok(())
    }
}

/// The file with the packets of one sound for one part.
fn sound_piece(track: &Track, sound: usize, part: usize) -> String {
    let container = if track.samples.is_some() {
        "mov"
    } else {
        "mp4"
    };
    format!("sound-{sound}-{part}.{container}")
}

/// Whether FFmpeg warned in `text` that it changed the time of a packet.
fn tells_of_times(text: &[u8]) -> bool {
    let words = b"Non-monotonic DTS";
    let mut lines = text.split(|&byte| matches!(byte, b'\n' | b'\r'));
    lines.any(|line| {
        level(line)
            .is_some_and(|(level, message)| level == b"warning" && message.starts_with(words))
    })
}

fn cannot_join(details: &[u8]) -> Error {
    Error::with_details(
        i18n(
            "The parts of this video could not be joined without converting it. Convert the whole video instead.",
        ),
        String::from_utf8_lossy(details).into_owned(),
    )
}

/// Mark the first frame of the HEVC piece at `path` as one whose link to what
/// came before is broken, as the standard wants of a splice: a decoder then
/// starts over there. Both kinds of frame are written alike but for the type.
fn break_link(path: &Path, cancel: &Cancel) -> Result<()> {
    /// `CRA_NUT`, a key frame that others shown before it may follow.
    const CLEAN: u8 = 21;
    /// `BLA_N_LP`, the same with none of those left.
    const BROKEN: u8 = 18;
    let first = [
        "-select_streams",
        "v:0",
        "-read_intervals",
        "%+#1",
        "-show_entries",
        "packet=pos,size",
    ];
    let report = ffprobe(path, &first, cancel)?;
    let packet = report.pointer("/packets/0").unwrap_or(&Value::Null);
    let (Some(mut place), Some(size)) =
        (number::<u64>(packet, "pos"), number::<u64>(packet, "size"))
    else {
        return Err(cannot_join(b"no first frame"));
    };
    let end = place + size;
    let file = File::options().read(true).write(true).open(path)?;
    // Each unit: its length in four bytes, then a header with the type.
    while place + 5 <= end {
        let mut unit = [0; 5];
        file.read_exact_at(&mut unit, place)?;
        let [a, b, c, d, header] = unit;
        if header >> 1 & 0x3f == CLEAN {
            file.write_all_at(&[header & 0x81 | BROKEN << 1], place + 4)?;
        }
        place += 4 + u64::from(u32::from_be_bytes([a, b, c, d]));
    }
    Ok(())
}
