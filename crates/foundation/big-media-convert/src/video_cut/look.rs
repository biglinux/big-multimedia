//! The frames a part can be cut at, found from the packets around its ends.

use std::collections::BTreeSet;
use std::io::{self, BufRead as _};
use std::path::Path;
use std::process::Command;

use big_media_data::media_probe::LOCAL_INPUT_PROTOCOLS;

use super::{
    Codec, Copied, Encoded, Found, Obstacle, Packet, Source, Span, Stretch, open, outside,
};
use crate::error::Result;
use crate::media::Cut;
use crate::process::{Cancel, captured, program};
use crate::render::ffmpeg;

/// Seconds read before a cut and after it to find its key frames. Most files
/// have one every few seconds, some every ten, a screen recording fewer.
const REACHES: [(f64, f64); 3] = [(0.2, 3.0), (12.0, 12.0), (60.0, 60.0)];
/// Read past the end of a part: sound can lie this far behind its picture.
pub(super) const INTERLEAVING: f64 = 2.0;
/// Parts up to this long are looked through whole.
const SHORT_PART: f64 = 20.0;
/// A player rounds the time of a frame by less than this.
const ROUNDING: f64 = 0.000_5;
/// Bytes of the packets listed around one cut.
const LIST_LIMIT: usize = 16 * 1024 * 1024;

/// Finds the frames to cut at.
pub(super) struct Look<'a> {
    pub(super) path: &'a Path,
    pub(super) source: &'a Source,
    pub(super) cancel: &'a Cancel,
}

pub(super) type Around = (Stretch, Vec<Packet>);

impl Look<'_> {
    /// The packets from the key frame before the second `from`, on the file's
    /// clock, until `to`.
    fn packets(&self, from: f64, to: f64) -> Result<Vec<Packet>> {
        let mut command = program("ffprobe")?;
        let from = if from > self.source.origin {
            format!("{from:.6}")
        } else {
            String::new()
        };
        command
            .args(LOCAL_INPUT_PROTOCOLS)
            .args(["-v", "error", "-of", "csv=p=0", "-show_entries"])
            .arg("packet=stream_index,pts,dts,duration,flags")
            .args(["-read_intervals", &format!("{from}%{to:.6}")])
            .arg("-i")
            .arg(self.path);
        let list = captured(self.cancel, command, LIST_LIMIT)?;
        Ok(list
            .lines()
            .map_while(io::Result::ok)
            .filter_map(|line| Packet::read(&line))
            .collect())
    }

    fn is_picture(&self, packet: &Packet) -> bool {
        packet.stream == self.source.picture.index
    }

    /// When `key` is decoded. Matroska does not say, and FFmpeg finds out only
    /// after some frames: `None` when reading from earlier would tell. At the
    /// start of the file it goes by the count of frames held back.
    fn decoded(&self, key: &Packet, read_from: f64) -> Option<i64> {
        let held = self.source.reordered * key.lasts;
        let at_start = (read_from <= self.source.origin).then_some(key.shown - held);
        key.decoded.or(at_start)
    }

    /// The first of the key frames `keys` after which all decodes without what
    /// comes before it. H.264 marks more frames as key frames than those.
    fn beginning_anew<'a>(&self, keys: &[&'a Packet]) -> Result<Option<&'a Packet>> {
        let shown = || keys.iter().map(|key| key.shown);
        let (Some(first), Some(last)) = (shown().min(), shown().max()) else {
            return Ok(None);
        };
        if self.source.codec != Codec::H264 {
            return Ok(keys.first().copied());
        }
        let mut command = ffmpeg()?;
        let picture = &self.source.picture;
        let [from, to] = [first, last].map(|ticks| picture.base.seconds(ticks));
        self.open(&mut command, from, to - from + 1.0);
        // Unit type 5 is a slice of a frame nothing after it looks behind. The
        // frames without one are left out, and the others listed by their times.
        command
            .args(["-map", &format!("0:{}", picture.index), "-c", "copy"])
            .args(["-copyinkf", "-copypriorss", "1", "-bsf:v"])
            .arg("noise=drop='not(key)',h264_mp4toannexb,filter_units=pass_types=5,setts=PTS")
            .args(["-f", "framecrc", "pipe:1"]);
        let list = captured(self.cancel, command, LIST_LIMIT)?;
        let begin: BTreeSet<i64> = String::from_utf8_lossy(&list)
            .lines()
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| line.split(',').nth(2)?.trim().parse().ok())
            .collect();
        let mut keys = keys.iter().copied();
        Ok(keys.find(|key| begin.contains(&key.shown)))
    }

    /// Open the source `seconds` long around the second `from`, both on the
    /// file's clock and with its time stamps.
    fn open(&self, command: &mut Command, from: f64, seconds: f64) {
        open(command, self.path, self.source, from, seconds);
    }

    /// The exact part `wanted`, and the packets around its ends.
    fn stretch(&self, wanted: Cut) -> Result<Found<Around>> {
        let origin = self.source.origin;
        let (start, stop) = (wanted.start + origin, wanted.stop + origin);
        for (before, after) in REACHES {
            let (around, at_end) = if stop - start <= SHORT_PART.max(after) {
                let all = self.packets(start - before, stop + INTERLEAVING)?;
                (all, None)
            } else {
                let at_start = self.packets(start - before, start + after)?;
                (
                    at_start,
                    Some(self.packets(stop - before, stop + INTERLEAVING)?),
                )
            };
            let Some(stretch) = self.between(&around, at_end.as_deref(), start, stop, before)?
            else {
                continue;
            };
            let around = around.into_iter().chain(at_end.into_iter().flatten());
            return Ok(Ok((stretch, around.collect())));
        }
        Ok(Err(Obstacle::KeyFrames))
    }

    /// The part from `start` to `stop`, told from the packets around each, or
    /// from all of them in `starting`; `None` when they do not reach a key frame.
    fn between(
        &self,
        starting: &[Packet],
        at_end: Option<&[Packet]>,
        start: f64,
        stop: f64,
        before: f64,
    ) -> Result<Option<Stretch>> {
        let base = self.source.picture.base;
        let starting: Vec<_> = starting.iter().filter(|one| self.is_picture(one)).collect();
        let ending: Vec<_> = match at_end {
            Some(ending) => ending.iter().filter(|one| self.is_picture(one)).collect(),
            None => starting.clone(),
        };
        let is_from = |packet: &&&Packet, time: f64| base.seconds(packet.shown) >= time - ROUNDING;
        let first = starting.iter().filter(|one| is_from(one, start));
        let Some(first) = first.map(|one| one.shown).min() else {
            return Ok(None);
        };
        let after = ending.iter().filter(|one| is_from(one, stop));
        let after = after.map(|one| one.shown).min();
        let Some(last) = ending.iter().map(|one| one.shown + one.lasts).max() else {
            return Ok(None);
        };
        let end = after.unwrap_or(last);
        if end <= first {
            return Err(outside());
        }
        let Some(key) = key_before(&starting, first) else {
            return Ok(None);
        };
        let encoded = |packets: &[&Packet], from, to, key: &Packet| Encoded {
            span: Span { from, to },
            key: key.shown,
            frames: packets
                .iter()
                .filter(|one| (from..to).contains(&one.shown))
                .count() as u64,
        };
        let whole = Stretch {
            head: Some(encoded(&starting, first, end, key)),
            copied: None,
            tail: None,
            sounds: Vec::new(),
        };

        let keys: Vec<_> = starting
            .iter()
            .copied()
            .filter(|one| one.is_key && one.shown >= first)
            .collect();
        let past_end = keys.iter().position(|key| key.shown >= end);
        let within = &keys[..past_end.unwrap_or(keys.len())];
        let Some(opening) = self.beginning_anew(within)? else {
            let is_whole = past_end.is_some() || at_end.is_none();
            return Ok(is_whole.then_some(whole));
        };
        // Frames that nothing shown earlier needs can go at any place.
        let ends_anywhere = self.source.codec == Codec::Other && self.source.reordered == 0;
        let (to, decoded_until) = match after {
            None => (end, None),
            Some(_) if ends_anywhere => (end, None),
            Some(_) => match last_key(&ending, end) {
                Some((_, key)) if key.shown <= opening.shown => return Ok(Some(whole)),
                Some((to, key)) => match self.decoded(key, stop - before) {
                    None => return Ok(None),
                    until => (to, until),
                },
                None => return Ok(None),
            },
        };
        let Some(decoded) = self.decoded(opening, start - before) else {
            return Ok(None);
        };
        let tail = if to < end {
            let Some(key) = key_before(&ending, to) else {
                return Ok(None);
            };
            Some(encoded(&ending, to, end, key))
        } else {
            None
        };
        Ok(Some(Stretch {
            head: (first < opening.shown).then(|| encoded(&starting, first, opening.shown, key)),
            copied: Some(Copied {
                span: Span {
                    from: opening.shown,
                    to,
                },
                decoded,
                decoded_until,
            }),
            tail,
            sounds: Vec::new(),
        }))
    }

    /// Each of `kept` at its exact frames.
    pub(super) fn exact(&self, kept: &[Cut]) -> Result<Found<Vec<Around>>> {
        kept.iter().map(|&cut| self.stretch(cut)).collect()
    }

    /// `kept` from the key frame before each part to the one after it, as one
    /// where two meet.
    pub(super) fn widened(&self, kept: &[Cut]) -> Result<Found<Vec<Around>>> {
        let mut widened = Vec::<Around>::new();
        // The key frame the part before goes up to.
        let mut reached = None;
        for &cut in kept {
            let Some(((stretch, around), closing)) = self.on_keys(cut)? else {
                return Ok(Err(Obstacle::KeyFrames));
            };
            if let Some((before, packets)) = widened.last_mut()
                && let (Some(one), Some(next)) = (&mut before.copied, &stretch.copied)
                && reached.is_some_and(|reached| next.span.from <= reached)
            {
                if next.span.to > one.span.to {
                    one.span.to = next.span.to;
                    one.decoded_until = next.decoded_until;
                }
                packets.extend(around);
            } else {
                widened.push((stretch, around));
            }
            reached = reached.max(Some(closing));
        }
        Ok(Ok(widened))
    }

    /// `cut` widened to the key frames around it, and when the later one is
    /// shown: in an open group the part ends some frames before it.
    fn on_keys(&self, cut: Cut) -> Result<Option<(Around, i64)>> {
        let base = self.source.picture.base;
        let origin = self.source.origin;
        let (start, stop) = (cut.start + origin, cut.stop + origin);
        for (before, after) in REACHES {
            let mut around = self.packets(start - before, start + INTERLEAVING)?;
            let picture = around.iter().filter(|one| self.is_picture(one));
            let keys: Vec<_> = picture
                .filter(|one| one.is_key && base.seconds(one.shown) <= start + ROUNDING)
                .rev()
                .collect();
            let opening = self.beginning_anew(&keys)?.copied();
            let ending = self.packets(stop - before, stop + after)?;
            let picture: Vec<_> = ending.iter().filter(|one| self.is_picture(one)).collect();
            let closing = picture.iter().enumerate().find_map(|(place, key)| {
                let to = first_shown(&picture[place..])?;
                let is_after = base.seconds(to) >= stop - ROUNDING;
                (key.is_key && is_after).then(|| (to, key.shown, self.decoded(key, stop - before)))
            });
            // Without one the part goes on to the end, if that was reached.
            let last = picture.iter().map(|one| one.shown + one.lasts).max();
            let last = last.filter(|&last| base.seconds(last) < stop + after / 2.0);
            let closing = closing.or(last.map(|last| (last, last, None)));
            let (Some(opening), Some((to, closing, decoded_until))) = (opening, closing) else {
                continue;
            };
            let Some(decoded) = self.decoded(&opening, start - before) else {
                continue;
            };
            let stretch = Stretch {
                head: None,
                copied: Some(Copied {
                    span: Span {
                        from: opening.shown,
                        to,
                    },
                    decoded,
                    decoded_until,
                }),
                tail: None,
                sounds: Vec::new(),
            };
            around.extend(ending);
            return Ok(Some(((stretch, around), closing)));
        }
        Ok(None)
    }
}

/// The earliest frame shown of `packets`, which begin with a key frame: in an
/// open group some frames after it in the file are shown before it.
fn first_shown(packets: &[&Packet]) -> Option<i64> {
    packets.iter().map(|one| one.shown).min()
}

/// The last key frame of `packets` shown by the tick `shown`.
fn key_before<'a>(packets: &[&'a Packet], shown: i64) -> Option<&'a Packet> {
    let mut packets = packets.iter().rev();
    packets
        .find(|one| one.is_key && one.shown <= shown)
        .copied()
}

/// Where copying a part that ends at `end` stops, and the key frame there.
fn last_key<'a>(ending: &[&'a Packet], end: i64) -> Option<(i64, &'a Packet)> {
    let is_last = |one: &&Packet| one.is_key && one.shown <= end;
    let place = ending.iter().rposition(is_last)?;
    Some((first_shown(&ending[place..])?, ending[place]))
}

impl Packet {
    /// A line of ffprobe: stream, shown, decoded, duration, flags. A packet
    /// without a time stamp cannot be chosen by it.
    fn read(line: &str) -> Option<Self> {
        let mut fields = line.split(',');
        Some(Self {
            stream: fields.next()?.parse().ok()?,
            shown: fields.next()?.parse().ok()?,
            decoded: fields.next()?.parse().ok(),
            lasts: fields.next()?.parse().unwrap_or(0),
            is_key: fields.next()?.starts_with('K'),
        })
    }
}
