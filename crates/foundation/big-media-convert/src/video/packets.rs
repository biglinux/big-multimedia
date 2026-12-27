//! The packets of a file: when each is shown, its size, and the key frames that
//! decoding can start from.

use std::ops::Range;
use std::path::Path;

use big_media_data::media_probe::LOCAL_INPUT_PROTOCOLS;

use super::source::VideoSource;
use crate::error::Result;
use crate::process::{Cancel, program, run_in_background};

/// Seconds looked back for a key frame, more each time: broadcasts have one a
/// second or two, and encoders left to themselves one in ten.
const LOOKED_BACK: [f64; 3] = [3.0, 15.0, 60.0];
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
/// `during`, only those near these times, as the file counts them.
pub(super) fn packets(
    path: &Path,
    is_list: bool,
    during: Option<Range<f64>>,
    cancel: &Cancel,
) -> Result<Packets> {
    let mut command = program("ffprobe")?;
    command.args(LOCAL_INPUT_PROTOCOLS);
    if is_list {
        command.args(["-f", "concat"]);
    }
    if let Some(Range { start, end }) = during {
        command.args(["-read_intervals", &format!("{start:.6}%{end:.6}")]);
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

impl VideoSource {
    /// The second of the last key frame until `time`, or the start where none is
    /// near. `None` where FFmpeg finds it by itself: in the files of televisions
    /// and camcorders it starts reading at any frame, and all until the next key
    /// frame would be missing.
    pub(super) fn key_frame_before(&self, time: f64, cancel: &Cancel) -> Result<Option<f64>> {
        if !matches!(self.media.format.as_str(), "mpegts" | "mpeg") {
            return Ok(None);
        }
        for back in LOOKED_BACK {
            let from = (time - back).max(0.0);
            let during = self.origin + from..self.origin + time + SAME;
            let found = packets(&self.path, false, Some(during), cancel)?;
            let last = found
                .of(self.picture.index, 0.0)
                .filter(|packet| packet.is_key && packet.time <= time + SAME)
                .map(|packet| packet.time)
                .reduce(f64::max);
            if last.is_some() {
                return Ok(last);
            }
            if from == 0.0 {
                break;
            }
        }
        Ok(Some(0.0))
    }
}
