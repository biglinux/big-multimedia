//! New files held under a size: with less detail, with a smaller picture, or
//! several of them.

use std::iter::{once, repeat};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Instant;

use big_media_data::media_probe::LOCAL_INPUT_PROTOCOLS;

use super::command::{Making, Prepared, Written};
use super::parts::{Piece, during, runs};
use super::picture::{Attempt, USUAL_RATE, h264_level, new_size, own_rate, short_side};
use super::queue::part_path;
use super::source::VideoSource;
use super::{
    Fitting, Look, Picture, PictureCodec, PictureEncoding, Quality, SizeLimit, Turn, VideoEntry,
};
use crate::error::Result;
use crate::media::Cut;
use crate::news::Step;
use crate::process::{Cancel, program, run_in_background};

/// From this limit on, a picture that can be copied goes into several files
/// instead of one that is worse: they take seconds and keep its quality.
const LARGE: u64 = 1_000_000_000;
/// Short sides of the smaller pictures a video can get.
const SHORT_SIDES: [u32; 5] = [2160, 1440, 1080, 720, 480];
/// The bits a picture takes go with this power of its side, and each step of
/// [`Quality`] leaves this part of them. Measured on phone recordings, where a
/// picture below [`Quality::Low`] looks worse than a smaller one of its size.
const SIDE_POWER: f64 = 1.8;
const STEP: f64 = 2.0 / 3.0;
/// The longer side of the largest H.264 picture televisions take.
const FULL_HD: u32 = 1920;
/// Encoders miss a bitrate by up to 3 %.
pub(super) const CLOSE: f64 = 0.97;
/// Encodings of a picture before giving up. One finds the bitrate, one meets
/// it, and one is for what the encoder missed.
const ATTEMPTS: usize = 3;
/// A video this many seconds long or longer is sampled in a few places before
/// an encoding that may be of no use.
const LONG: f64 = 60.0;
/// Part of a video that is sampled, and the most seconds of it.
const SAMPLED: f64 = 0.1;
const MOST_SAMPLED: f64 = 16.0;
/// Places sampled where each can last [`SHORTEST_SAMPLE`]. The sizes of real
/// recordings came out within 15 % so, and still pictures within a third.
const SAMPLES: f64 = 8.0;
const SHORTEST_SAMPLE: f64 = 0.5;
/// Frames after which encoders write a key frame that nothing else asks for.
const LONGEST_GROUP: f64 = 250.0;
/// Seconds FFmpeg takes to start and to end, of each time it encodes, and the
/// least part of its time that is work. Measured with 1080p and 720p pictures on
/// a processor of 16 threads and on its video card.
const STARTING: f64 = 0.5;
const LEAST_WORK: f64 = 0.2;
/// Bytes a file has besides its tracks, and those it takes to find a packet.
const HEADERS: u64 = 64 * 1024;
const INDEX: u64 = 16;
/// The packets of a usual picture and sound in a second.
const PACKETS: f64 = 75.0;

/// How the files of a video with a [`SizeLimit`] are made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Way {
    One,
    /// Several, with the picture copied.
    Copies,
    /// Several, with the picture encoded.
    Several,
}

impl VideoSource {
    /// Find how long the video lasts where the file does not say, as those a
    /// browser records: its size is shared out by the second.
    pub(super) fn measure(&mut self, cancel: &Cancel) -> Result<()> {
        if self.media.duration.is_some() {
            return Ok(());
        }
        let packets = packets(&self.path, false, cancel)?;
        let pictures = packets.of(self.picture.index, 0.0);
        if let Some(last) = pictures.map(|packet| packet.time).reduce(f64::max) {
            let rate = self.picture.mean_rate.unwrap_or(USUAL_RATE);
            self.media.duration = Some(last + 1.0 / rate.per_second());
        }
        Ok(())
    }

    /// The ways to try for `entry`, in order.
    pub(super) fn ways(&self, entry: &VideoEntry) -> Vec<Way> {
        let Some(limit) = entry.output.limit else {
            return vec![Way::One];
        };
        let can_stay = self.can_stay(entry);
        let is_small = self.is_within(limit);
        match (entry.output.picture, limit.fitting) {
            (_, Fitting::Detail) => vec![Way::One],
            (Picture::Kept, Fitting::Automatic | Fitting::Files) if is_small => {
                vec![Way::One, Way::Copies]
            }
            (Picture::Kept, Fitting::Automatic | Fitting::Files) => vec![Way::Copies],
            (Picture::Encoded(_), Fitting::Automatic) if can_stay && limit.bytes >= LARGE => {
                vec![Way::Copies, Way::One, Way::Several]
            }
            (Picture::Encoded(_), Fitting::Automatic) => vec![Way::One, Way::Several],
            (Picture::Encoded(_), Fitting::Files) if can_stay => vec![Way::Copies, Way::Several],
            (Picture::Encoded(_), Fitting::Files) => vec![Way::Several],
        }
    }

    /// What becomes of the picture on `way`. One already as it is wanted, and
    /// small enough, is not encoded again.
    pub(super) fn picture_on(&self, way: Way, entry: &VideoEntry) -> Picture {
        let stays = match (way, entry.output.limit) {
            (Way::One, limit) => {
                limit.is_none_or(|limit| self.is_within(limit)) && self.can_stay(entry)
            }
            (Way::Copies, _) => true,
            (Way::Several, _) => false,
        };
        match self.encoding(entry) {
            Some(encoding) if !stays => Picture::Encoded(encoding),
            _ => Picture::Kept,
        }
    }

    /// How the picture is encoded where `entry` asks for that.
    pub(super) fn encoding(&self, entry: &VideoEntry) -> Option<PictureEncoding> {
        let Picture::Encoded(mut encoding) = entry.output.picture else {
            return None;
        };
        if encoding.is_large_in_hevc && encoding.codec == PictureCodec::H264 {
            let (width, height) = new_size(&self.picture, entry, &encoding).unwrap_or_default();
            if width.max(height) > FULL_HD {
                encoding.codec = PictureCodec::Hevc;
            }
        }
        Some(encoding)
    }

    /// With some room for another container.
    pub(super) fn is_within(&self, limit: SizeLimit) -> bool {
        self.identity.size() as f64 <= limit.bytes as f64 * CLOSE
    }

    /// Whether encoding the picture as `entry` asks would only lose detail.
    pub(super) fn can_stay(&self, entry: &VideoEntry) -> bool {
        let Some(encoding) = self.encoding(entry) else {
            return true;
        };
        let track = &self.picture;
        let codec = match encoding.codec {
            PictureCodec::H264 => "h264",
            PictureCodec::Hevc => "hevc",
            PictureCodec::Av1 => "av1",
            PictureCodec::Vp9 => "vp9",
            PictureCodec::ProRes => "prores",
        };
        let has_rate = |rate| track.mean_rate.is_some_and(|own| !own.differs(rate));
        let side = |encoding| short_side(track, entry, encoding).ok();
        let whole = PictureEncoding {
            fit: None,
            ..encoding
        };
        let plays_as_well = match encoding.codec {
            PictureCodec::H264 => track.plays_as_h264(h264_level(track.size(), own_rate(track))),
            PictureCodec::Vp9 => !track.is_deep(),
            PictureCodec::Hevc | PictureCodec::Av1 | PictureCodec::ProRes => true,
        };
        !encoding.is_forced
            && track.codec == codec
            && plays_as_well
            && !track.is_interlaced
            && encoding.rate.is_none_or(has_rate)
            && side(&encoding) == side(&whole)
            && entry.crop.is_none()
            && entry.turn == Turn::None
            && !entry.is_mirrored
            && entry.look == Look::NONE
            && entry.cuts.is_empty()
    }
}

/// The part of its bits that a picture of `side` gets once its side is
/// `smaller`, when it would get `paid` of them.
fn paid_at(smaller: u32, side: u32, paid: f64) -> f64 {
    paid * (f64::from(side) / f64::from(smaller)).powf(SIDE_POWER)
}

/// The short side at which a picture of `side` looks best in `paid` of the bits
/// it takes at `quality`, if any is worth looking at. Where they do not pay for
/// that, a smaller one with it looks better.
fn side_within(side: u32, quality: Quality, paid: f64) -> Option<u32> {
    let paid = |smaller| paid_at(smaller, side, paid);
    let smaller = SHORT_SIDES.into_iter().filter(|&smaller| smaller < side);
    let sides: Vec<_> = once(side).chain(smaller).collect();
    let poorest = STEP.powi(Quality::Lowest as i32 - quality as i32);
    let last = sides.last().filter(|side| paid(**side) >= poorest);
    let mut sides = sides.iter();
    sides.find(|side| paid(**side) >= 1.0).or(last).copied()
}

/// What a few parts of a picture tell of all of it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Sampled {
    pub(super) bytes: f64,
    /// Seconds that encoding it takes.
    pub(super) takes: f64,
}

/// How a picture is encoded to take less room than it would.
pub(super) struct Squeezed<'a> {
    pub(super) attempt: Attempt<'a>,
    /// It gets less than [`Quality::Low`] needs at its size.
    pub(super) is_poor: bool,
}

/// The parts of a video of this many `seconds` to sample.
fn samples(seconds: f64) -> impl Iterator<Item = Cut> {
    let all = (seconds * SAMPLED).clamp(SHORTEST_SAMPLE, MOST_SAMPLED);
    let count = (all / SHORTEST_SAMPLE).floor().clamp(1.0, SAMPLES);
    let every = seconds / count;
    let lasts = (all / count).min(every);
    (0..count as u32).map(move |number| {
        let start = every.mul_add(f64::from(number), (every - lasts) / 2.0);
        Cut {
            start,
            stop: start + lasts,
        }
    })
}

/// The bytes of a picture that lasts `of_all` times as long as samples with the
/// packets `sampled`. Each of the `runs` that made them begins with a key frame,
/// which the picture has more seldom, unless it has `begun` of them.
fn whole(
    sampled: impl Iterator<Item = Packet>,
    runs: usize,
    of_all: f64,
    begun: Option<f64>,
) -> f64 {
    let (keys, others): (Vec<_>, Vec<_>) = sampled.partition(|packet| packet.is_key);
    let mean = |packets: &[Packet]| {
        let bytes: u64 = packets.iter().map(|packet| packet.bytes).sum();
        bytes as f64 / packets.len().max(1) as f64
    };
    let frames = (keys.len() + others.len()) as f64 * of_all;
    let within = keys.len().saturating_sub(runs) as f64 * of_all;
    let of_keys = begun.map_or((frames / LONGEST_GROUP).max(1.0) + within, |begun| {
        begun.max(within)
    });
    let of_keys = of_keys.min(frames);
    if others.is_empty() {
        return mean(&keys) * frames;
    }
    mean(&keys) * of_keys + mean(&others) * (frames - of_keys)
}

/// A packet of a file, at the second it is shown.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Packet {
    stream: u32,
    time: f64,
    bytes: u64,
    is_key: bool,
}

impl Packet {
    /// A line of ffprobe: stream, shown, decoded, size, flags.
    fn read(line: &str) -> Option<Self> {
        let mut fields = line.split(',');
        let stream = fields.next()?.parse().ok()?;
        let (shown, decoded) = (fields.next()?.parse(), fields.next()?.parse());
        let time: f64 = shown.or(decoded).ok()?;
        Some(Self {
            stream,
            time: time.is_finite().then_some(time)?,
            bytes: fields.next()?.parse().ok()?,
            is_key: fields.next()?.contains('K'),
        })
    }
}

/// The packets of a file, counted from its start.
struct Packets(Vec<Packet>);

impl Packets {
    fn of(&self, stream: u32, later: f64) -> impl Iterator<Item = Packet> {
        let packets = self.0.iter().filter(move |packet| packet.stream == stream);
        packets.map(move |packet| Packet {
            time: packet.time + later,
            ..*packet
        })
    }
}

/// List the packets of the file at `path`, or of the files it lists.
fn packets(path: &Path, is_list: bool, cancel: &Cancel) -> Result<Packets> {
    let mut command = program("ffprobe")?;
    command.args(LOCAL_INPUT_PROTOCOLS);
    if is_list {
        command.args(["-f", "concat"]);
    }
    command
        .args(["-v", "error", "-of", "csv=p=0", "-show_entries"])
        .arg("packet=stream_index,pts_time,dts_time,size,flags:format=start_time")
        .arg("-i")
        .arg(path);
    let mut packets = Vec::new();
    let mut origin = 0.0;
    let mut rest = Vec::new();
    run_in_background(cancel, vec![command], &|_| {}, |data| {
        rest.extend_from_slice(data);
        let end = rest.iter().rposition(|&byte| byte == b'\n');
        let lines: Vec<u8> = rest.drain(..end.map_or(0, |end| end + 1)).collect();
        for line in String::from_utf8_lossy(&lines).lines() {
            match Packet::read(line) {
                Some(packet) => packets.push(packet),
                None => origin = line.parse().unwrap_or(origin),
            }
        }
        Ok(true)
    })?;
    for packet in &mut packets {
        packet.time -= origin;
    }
    Ok(Packets(packets))
}

/// What a video holds from one key frame until the next.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Group {
    start: f64,
    bytes: u64,
    /// The file has pictures after its key frame that are shown before it.
    is_open: bool,
}

fn groups(
    pictures: impl Iterator<Item = Packet>,
    sounds: impl Iterator<Item = Packet>,
) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    for packet in pictures {
        if packet.is_key && groups.last().is_none_or(|last| packet.time > last.start) {
            groups.push(Group {
                start: packet.time,
                bytes: 0,
                is_open: false,
            });
        }
        if let Some(last) = groups.last_mut() {
            last.bytes += packet.bytes + INDEX;
            last.is_open |= packet.time < last.start;
        }
    }
    for packet in sounds {
        let place = groups.partition_point(|group| group.start <= packet.time);
        if let Some(group) = groups.get_mut(place.saturating_sub(1)) {
            group.bytes += packet.bytes + INDEX;
        }
    }
    groups
}

/// The groups that the files begin with when each holds at most `room` bytes:
/// as few as can be, and as even. None when a group alone is larger.
fn beginnings(groups: &[Group], room: u64) -> Option<Vec<usize>> {
    let filled = |room: u64| {
        let mut begins = vec![0];
        let mut bytes = 0;
        for (number, group) in groups.iter().enumerate() {
            if group.bytes > room {
                return None;
            }
            if bytes + group.bytes > room {
                begins.push(number);
                bytes = 0;
            }
            bytes += group.bytes;
        }
        Some(begins)
    };
    let mut best = filled(room)?;
    let (mut least, mut most) = (0, room);
    while least < most {
        let middle = least.midpoint(most);
        match filled(middle).filter(|begins| begins.len() == best.len()) {
            Some(begins) => {
                best = begins;
                most = middle;
            }
            None => least = middle + 1,
        }
    }
    Some(best)
}

fn part(span: &Range<f64>, of: f64) -> Range<f64> {
    span.start..span.start + (span.end - span.start) * of
}

impl Making<'_> {
    /// Write files of at most `limit`, or `None` when that cannot be on `way`.
    /// The fraction done goes through `span`.
    pub(super) fn within(
        &self,
        limit: SizeLimit,
        way: Way,
        prepared: &mut Prepared,
        span: Range<f64>,
    ) -> Result<Option<Vec<Written>>> {
        match (way, self.streams.picture) {
            (Way::One, Picture::Kept) => {
                let written = self.write(prepared, span)?;
                Ok((written.bytes()? <= limit.bytes).then(|| vec![written]))
            }
            (Way::One, Picture::Encoded(encoding)) => {
                let written = self.one_within(limit, encoding, prepared, span)?;
                Ok(written.map(|written| vec![written]))
            }
            (Way::Copies | Way::Several, Picture::Kept) => {
                self.several_within(limit.bytes, prepared, span)
            }
            (Way::Copies | Way::Several, Picture::Encoded(encoding)) => {
                let attempt = self.for_several(limit, encoding)?;
                let encoded = part(&span, 0.9);
                let pictures = self.pictures(&attempt, &self.runs(), prepared.path(), &encoded)?;
                prepared.pictures = Some(pictures);
                self.several_within(limit.bytes, prepared, encoded.end..span.end)
            }
        }
    }

    /// How a picture is encoded for several files: the smallest when there was
    /// no way to make one of it.
    pub(super) fn for_several(
        &self,
        limit: SizeLimit,
        encoding: PictureEncoding,
    ) -> Result<Attempt<'_>> {
        let [.., smallest] = SHORT_SIDES;
        let side = short_side(&self.source.picture, self.entry, &encoding)?;
        let is_smaller = limit.fitting == Fitting::Automatic && side > smallest;
        let fit = if is_smaller {
            Some((u32::MAX, smallest))
        } else {
            encoding.fit
        };
        Ok(Attempt {
            begins_every: Some(self.begins_every(limit.bytes)),
            ..self.attempt(PictureEncoding { fit, ..encoding })
        })
    }

    /// Seconds after which a file can begin again: about ten times in each, so
    /// that they come out even. The source tells how large they will be.
    fn begins_every(&self, limit: u64) -> f64 {
        let seconds = self.source.seconds().unwrap_or(0.0);
        let each = limit as f64 / self.source.identity.size() as f64 * seconds;
        (each / 10.0).clamp(0.5, 4.0)
    }

    /// One file with as much detail as the job asks, or as `limit` lets it have.
    fn one_within(
        &self,
        limit: SizeLimit,
        encoding: PictureEncoding,
        prepared: &mut Prepared,
        mut span: Range<f64>,
    ) -> Result<Option<Written>> {
        let mut attempt = self.attempt(encoding).counting();
        let is_likely = self.source.identity.size() <= limit.bytes;
        if !is_likely && self.seconds() >= LONG {
            let whole = self.sampled(&attempt, prepared.path(), &mut span)?;
            let room = limit.bytes as f64 - self.besides(&prepared.sounds)?;
            if whole.bytes > room {
                match self.squeezed(encoding, room, limit.fitting, prepared.path(), &mut span)? {
                    Some(squeezed) => attempt = squeezed.attempt,
                    None => return Ok(None),
                }
            }
        }
        for _ in 0..ATTEMPTS {
            let encoded = part(&span, 0.7);
            let pictures = self.pictures(&attempt, &self.runs(), prepared.path(), &encoded)?;
            let bytes = pictures.bytes as f64;
            prepared.pictures = Some(pictures);
            let written = part(&(encoded.end..span.end), 0.2);
            span.start = written.end;
            let file = self.write(prepared, written)?;
            let size = file.bytes()?;
            if size <= limit.bytes {
                return Ok(Some(file));
            }
            let room = limit.bytes as f64 - (size as f64 - bytes);
            let next = match attempt.bitrate {
                Some(bitrate) => (room > 0.0).then(|| Attempt {
                    bitrate: Some(bitrate * room / bytes * CLOSE),
                    is_counted: true,
                    ..attempt
                }),
                None => self
                    .squeezed(encoding, room, limit.fitting, prepared.path(), &mut span)?
                    .map(|Squeezed { attempt: next, .. }| Attempt {
                        is_counted: attempt.counts && next.encoding == encoding,
                        ..next
                    }),
            };
            match next {
                Some(next) => attempt = next,
                None => return Ok(None),
            }
        }
        Ok(None)
    }

    /// How to make a picture of `room` bytes with less detail than `encoding`
    /// asks for, if that is worth looking at.
    pub(super) fn squeezed(
        &self,
        encoding: PictureEncoding,
        room: f64,
        fitting: Fitting,
        folder: &Path,
        span: &mut Range<f64>,
    ) -> Result<Option<Squeezed<'_>>> {
        let seconds = self.seconds();
        if room <= 0.0 || seconds <= 0.0 || encoding.codec == PictureCodec::ProRes {
            // ProRes has no bitrate to choose.
            return Ok(None);
        }
        let mut fit = encoding.fit;
        let mut is_poor = false;
        if fitting == Fitting::Automatic {
            let quality = encoding.quality.max(Quality::Low);
            let sharp = PictureEncoding {
                quality,
                ..encoding
            };
            let paid = room / self.sampled(&self.attempt(sharp), folder, span)?.bytes;
            let side = short_side(&self.source.picture, self.entry, &encoding)?;
            let Some(within) = side_within(side, quality, paid) else {
                return Ok(None);
            };
            is_poor = paid_at(within, side, paid) < 1.0;
            if within < side {
                fit = Some((u32::MAX, within));
            }
        }
        Ok(Some(Squeezed {
            attempt: Attempt {
                bitrate: Some(room * CLOSE * 8.0 / seconds),
                ..self.attempt(PictureEncoding { fit, ..encoding })
            },
            is_poor,
        }))
    }

    /// About what the picture takes, from a few short parts of it encoded in
    /// `folder`. The fraction done goes to the new start of `span`.
    pub(super) fn sampled(
        &self,
        attempt: &Attempt<'_>,
        folder: &Path,
        span: &mut Range<f64>,
    ) -> Result<Sampled> {
        let samples = samples(self.seconds()).flat_map(|sample| self.during(sample));
        let samples: Vec<_> = samples.collect();
        let runs = runs(&samples, self.entry.look.is_steady);
        let runs: Vec<_> = runs.into_iter().map(Some).collect();
        let sampling = part(span, 0.1);
        let began = Instant::now();
        let pictures = self.pictures(attempt, &runs, folder, &sampling)?;
        let took = began.elapsed().as_secs_f64();
        span.start = sampling.end;
        let worked = (took - STARTING * runs.len() as f64).max(took * LEAST_WORK);
        let of_all = self.seconds() / super::parts::seconds(&samples);
        let packets = packets(&pictures.path, pictures.is_list, self.cancel)?;
        let begun = attempt.begins_every.map(|every| self.seconds() / every);
        Ok(Sampled {
            bytes: whole(packets.of(0, 0.0), runs.len(), of_all, begun),
            takes: worked * of_all,
        })
    }

    /// About how many bytes the file has besides its picture, with `sounds` as
    /// its sounds that were made already.
    pub(super) fn besides(&self, sounds: &[Option<PathBuf>]) -> Result<f64> {
        let seconds = self.seconds();
        let mut bytes = HEADERS as f64 + seconds * PACKETS * INDEX as f64;
        let made = sounds.iter().map(Option::as_ref).chain(repeat(None));
        for ((track, sound), path) in self.streams.sounds.iter().zip(made) {
            bytes += if let Some(path) = path {
                std::fs::metadata(path)?.len() as f64
            } else {
                let stream = self.source.media.audio(Some(track.stream))?;
                sound.bits(stream) * seconds / 8.0
            };
        }
        Ok(bytes)
    }

    /// The parts of the source that the new video shows during `stretch`.
    fn during(&self, stretch: Cut) -> Vec<Cut> {
        if self.parts.is_empty() {
            vec![stretch]
        } else {
            during(self.parts, stretch)
        }
    }

    /// Files that begin at key frames of the picture, which is only copied.
    fn several_within(
        &self,
        limit: u64,
        prepared: &Prepared,
        span: Range<f64>,
    ) -> Result<Option<Vec<Written>>> {
        let groups = self.groups(prepared)?;
        let listed = part(&span, 0.1);
        let mut span = listed.end..span.end;
        (self.tell)(Step::at(span.start));
        let end = self.seconds();
        let mut besides = HEADERS;
        for _ in 0..ATTEMPTS {
            let room = limit.saturating_sub(besides);
            let Some(begins) = beginnings(&groups, room) else {
                return Ok(None);
            };
            let writing = part(&span, 0.7);
            span.start = writing.end;
            if begins.len() < 2 {
                let written = self.write(prepared, writing)?;
                if written.bytes()? <= limit {
                    return Ok(Some(vec![written]));
                }
                besides += written.bytes()? - limit;
                continue;
            }
            let share = (writing.end - writing.start) / begins.len() as f64;
            let mut files = Vec::with_capacity(begins.len());
            for (number, &begin) in begins.iter().enumerate() {
                let next = begins.get(number + 1).map(|&next| groups[next]);
                let piece = Piece {
                    stretch: Cut {
                        start: if number == 0 {
                            0.0
                        } else {
                            groups[begin].start
                        },
                        stop: next.map_or(end, |next| next.start),
                    },
                    takes_next: next.is_some_and(|next| next.is_open),
                };
                let parts = self.during(piece.stretch);
                let start = share.mul_add(number as f64, writing.start);
                let wanted = part_path(self.wanted, number, begins.len());
                let making = Making {
                    parts: &parts,
                    piece: Some(piece),
                    wanted: &wanted,
                    ..*self
                };
                files.push(making.write(prepared, start..start + share)?);
            }
            let mut largest = 0;
            for file in &files {
                largest = largest.max(file.bytes()?);
            }
            if largest <= limit {
                return Ok(Some(files));
            }
            besides += largest - limit;
        }
        Ok(None)
    }

    /// What the new video holds, by its key frames.
    fn groups(&self, prepared: &Prepared) -> Result<Vec<Group>> {
        let picture = &self.source.picture;
        let has_source = prepared.pictures.is_none() || prepared.sounds.contains(&None);
        let source = if has_source {
            packets(&self.source.path, false, self.cancel)?
        } else {
            Packets(Vec::new())
        };
        let made = match &prepared.pictures {
            Some(made) => {
                let packets = packets(&made.path, made.is_list, self.cancel)?;
                Some((packets, made.begins))
            }
            None => None,
        };
        let mut sounds = Vec::new();
        for ((track, _), path) in self.streams.sounds.iter().zip(&prepared.sounds) {
            match path {
                Some(path) => sounds.extend(packets(path, false, self.cancel)?.of(0, 0.0)),
                None => sounds.extend(source.of(track.stream, self.entry.sound_delay)),
            }
        }
        Ok(match made {
            Some((made, begins)) => groups(made.of(0, begins), sounds.into_iter()),
            None => groups(source.of(picture.index, 0.0), sounds.into_iter()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_gets_smaller_before_it_gets_poor() {
        for (side, paid, within) in [
            (1080, 1.0, Some(1080)),
            (1080, 0.9, Some(720)),
            (1080, 0.4, Some(480)),
            (1080, 0.11, Some(480)),
            (1080, 0.09, None),
            (480, 0.5, Some(480)),
            (360, 0.5, Some(360)),
            (360, 0.4, None),
        ] {
            assert_eq!(
                side_within(side, Quality::Low, paid),
                within,
                "{side} {paid}"
            );
        }
        assert_eq!(side_within(480, Quality::Lowest, 0.9), None);
    }

    fn group(bytes: u64) -> Group {
        Group {
            start: 0.0,
            bytes,
            is_open: false,
        }
    }

    #[test]
    fn files_are_as_few_and_as_even_as_can_be() {
        for (groups, room, begins) in [
            (&[4, 4, 4, 4, 4][..], 12, Some(vec![0, 3])),
            (&[4, 4, 4, 4, 4], 20, Some(vec![0])),
            (&[1, 1, 1, 9, 1], 10, Some(vec![0, 3])),
            (&[2, 2, 2, 2, 2, 2, 2], 6, Some(vec![0, 3, 6])),
            (&[2, 7, 2], 6, None),
            (&[], 6, Some(vec![0])),
        ] {
            let sizes: Vec<_> = groups.iter().copied().map(group).collect();
            assert_eq!(beginnings(&sizes, room), begins, "{groups:?} {room}");
        }
    }

    /// Two samples of a still picture, with a cut in the second.
    #[test]
    fn a_key_frame_of_a_sample_is_not_counted_for_the_whole() {
        let packet = |is_key, bytes| Packet {
            stream: 0,
            time: 0.0,
            bytes,
            is_key,
        };
        let mut packets = vec![packet(false, 10); 47];
        packets.extend([packet(true, 1000); 3]);
        let whole = |of_all, begun| whole(packets.iter().copied(), 2, of_all, begun);
        // Of 500 frames 2 begin a group and 10 a scene.
        assert_eq!(whole(10.0, None), 12.0 * 1000.0 + 488.0 * 10.0);
        assert_eq!(whole(10.0, Some(20.0)), 20.0 * 1000.0 + 480.0 * 10.0);
        let intra = [packet(true, 1000); 4];
        let all = super::whole(intra.into_iter(), 2, 10.0, None);
        assert_eq!(all, 40.0 * 1000.0);
    }

    #[test]
    fn packets_belong_to_the_key_frame_they_follow() {
        let packets = |lines: &[&str]| -> Vec<_> {
            lines.iter().filter_map(|line| Packet::read(line)).collect()
        };
        let pictures = packets(&[
            "0,0.000000,-0.080000,100,K__",
            "0,0.040000,0.040000,10,___",
            "0,1.000000,0.920000,100,K__",
            "0,0.960000,0.960000,10,___",
            "0,N/A,1.040000,10,___",
            "0,N/A,N/A,10,___",
        ]);
        let sounds = packets(&["1,-0.020000,-0.020000,1,K__", "1,0.990000,0.990000,1,K__"]);
        let groups = groups(pictures.into_iter(), sounds.into_iter());
        let found: Vec<_> = groups
            .iter()
            .map(|group| (group.start, group.bytes, group.is_open))
            .collect();
        let bytes = |packets: u64, sizes: u64| packets * INDEX + sizes;
        assert_eq!(
            found,
            [(0.0, bytes(4, 112), false), (1.0, bytes(3, 120), true)]
        );
        for line in [
            "",
            "0.000000",
            "0,1.0,1.0",
            "0,nan,nan,5,K__",
            "0,1.0,1.0,-5,K__",
        ] {
            assert_eq!(Packet::read(line), None, "{line}");
        }
    }
}
