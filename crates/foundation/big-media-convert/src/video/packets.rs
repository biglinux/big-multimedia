//! The packets of a file: when each is shown, its size, and the key frames that
//! decoding can start from.

use std::ops::Range;
use std::path::Path;

use super::source::VideoSource;
use crate::error::Result;
use crate::media::Cut;
use crate::process::{Cancel, program, run_in_background};
use crate::render::ffmpeg;
use crate::sequence::open_own;

/// Seconds looked back for a key frame, more each time: broadcasts have one a
/// second or two, and encoders left to themselves one in ten.
const LOOKED_BACK: [f64; 3] = [3.0, 15.0, 60.0];
/// Seconds read around a key frame to find it.
const NEAR: f64 = 0.1;
/// Seconds a frame has to stay for a person to see that it does.
const STAYS: f64 = 0.1;
/// Times this near are one, rounded differently.
const SAME: f64 = 0.002;

/// A packet of a file, at the second it is shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Packet {
    pub(super) stream: u32,
    pub(super) time: f64,
    pub(super) bytes: u64,
    pub(super) is_key: bool,
}

impl Packet {
    /// A line of ffprobe: stream, shown, decoded, size, flags.
    pub(super) fn read(line: &str) -> Option<Self> {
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
pub(super) struct Packets(pub(super) Vec<Packet>);

impl Packets {
    pub(super) fn of(&self, stream: u32, later: f64) -> impl Iterator<Item = Packet> {
        let packets = self.0.iter().filter(move |packet| packet.stream == stream);
        packets.map(move |packet| Packet {
            time: packet.time + later,
            ..*packet
        })
    }
}

/// List the packets of the file at `path`, or of the files it lists. With
/// `only`, those of one stream near these times, as the file counts them.
pub(super) fn packets(
    path: &Path,
    only: Option<(u32, Range<f64>)>,
    cancel: &Cancel,
) -> Result<Packets> {
    let mut command = program("ffprobe")?;
    if let Some((stream, Range { start, end })) = only {
        // Of several, the first to reach the end would end the reading.
        command
            .args(["-select_streams", &stream.to_string()])
            .args(["-read_intervals", &format!("{start:.6}%{end:.6}")]);
    }
    command
        .args(["-v", "error", "-of", "csv=p=0", "-show_entries"])
        .arg("packet=stream_index,pts_time,dts_time,size,flags:format=start_time");
    open_own(&mut command, path);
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

impl VideoSource {
    /// The second of the key frame to read from, for all since `time` to be
    /// decoded, or the start where none is near. `None` where FFmpeg finds it by
    /// itself.
    pub(super) fn key_frame_before(&self, time: f64, cancel: &Cancel) -> Result<Option<f64>> {
        // In the files of televisions and camcorders it starts reading at any
        // frame, and all until the next key frame would be missing.
        let starts_anywhere = matches!(self.media.format.as_str(), "mpegts" | "mpeg");
        let last = starts_anywhere.then(|| self.key_frame(0, time, cancel));
        let last = last.transpose()?;
        if self.picture.codec != "h264" {
            return Ok(last);
        }
        match self.frames_to_complete(last.unwrap_or(time), cancel)? {
            0 => Ok(last),
            frames => self.key_frame(frames, time, cancel).map(Some),
        }
    }

    /// For each of `parts`, which are in order, the second at which the frame shown
    /// at its start came on, or the start itself where the next is about to come.
    /// Empty where all frames last the same.
    pub(super) fn shown_from(&self, parts: &[Cut], cancel: &Cancel) -> Result<Vec<f64>> {
        let ([first, ..], [.., last]) = (parts, parts) else {
            return Ok(Vec::new());
        };
        if self.picture.grid().is_some() {
            return Ok(Vec::new());
        }
        let mut shown = Vec::new();
        for back in LOOKED_BACK {
            let from = (first.start - back).max(0.0);
            let during = self.origin + from..self.origin + last.start + STAYS;
            let found = packets(&self.path, Some((self.picture.index, during)), cancel)?;
            shown = found
                .of(self.picture.index, 0.0)
                .map(|it| it.time)
                .collect();
            shown.sort_by(f64::total_cmp);
            if from == 0.0 || shown.first().is_some_and(|&time| time <= first.start) {
                break;
            }
        }
        let comes_on = |part: &Cut| {
            let next = shown.partition_point(|&time| time <= part.start + SAME);
            let is_near = shown
                .get(next)
                .is_some_and(|&next| next < part.start + STAYS);
            let before = next.checked_sub(1).filter(|_| !is_near);
            before.map_or(part.start, |before| (shown[before] - SAME).min(part.start))
        };
        Ok(parts.iter().map(comes_on).collect())
    }

    /// The second of the last key frame with at least `frames` after it until
    /// `time`, or the start where there is none near.
    fn key_frame(&self, frames: usize, time: f64, cancel: &Cancel) -> Result<f64> {
        for back in LOOKED_BACK {
            let from = (time - back).max(0.0);
            let during = self.origin + from..self.origin + time + SAME;
            let found = packets(&self.path, Some((self.picture.index, during)), cancel)?;
            let mut shown: Vec<_> = found
                .of(self.picture.index, 0.0)
                .filter(|packet| packet.time <= time + SAME)
                .collect();
            shown.sort_by(|one, other| other.time.total_cmp(&one.time));
            if let Some(key) = shown.iter().skip(frames).find(|packet| packet.is_key) {
                return Ok(key.time);
            }
            if from == 0.0 {
                break;
            }
        }
        Ok(0.0)
    }

    /// How many frames after the H.264 key frame before `time` its picture is
    /// complete. Cameras and live encoders that never send a large frame bring it
    /// little by little.
    fn frames_to_complete(&self, time: f64, cancel: &Cancel) -> Result<usize> {
        let mut command = ffmpeg()?;
        let from = (time - NEAR).max(0.0);
        let length = 2.0 * NEAR;
        command.args(["-ss", &format!("{from:.6}"), "-t", &format!("{length:.6}")]);
        open_own(&mut command, &self.path);
        // Of the frame, only the units that tell how it can be decoded.
        command
            .args(["-map", &format!("0:{}", self.picture.index), "-c", "copy"])
            .args(["-frames:v", "1", "-bsf:v"])
            .arg("noise=drop='not(key)',filter_units=pass_types=5-6,trace_headers")
            .args(["-f", "null", "-"]);
        let printed = run_in_background(cancel, vec![command], &|_| {}, |_| Ok(true))?;
        let text = String::from_utf8_lossy(&printed.text);
        let told = text
            .lines()
            .find(|line| line.contains(" recovery_frame_cnt "));
        let frames = told.and_then(|line| line.rsplit(" = ").next()?.trim().parse().ok());
        Ok(frames.unwrap_or(0))
    }
}
