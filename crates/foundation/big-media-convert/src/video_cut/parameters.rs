//! The parameter sets of H.264 pieces, told in the header of each.
//!
//! A piece copied and one encoded have sets of their own. They are also beside
//! the key frames, but a player that keeps to the standard reads an `avc1` file's
//! from its header alone.

use std::fs::File;
use std::io;
use std::ops::Range;
use std::os::unix::fs::FileExt as _;
use std::path::{Path, PathBuf};

/// The boxes down to the settings, by their names and the bytes each has before
/// those within it.
const BOXES: [(&[&[u8; 4]], usize); 8] = [
    (&[b"moov"], 0),
    (&[b"trak"], 0),
    (&[b"mdia"], 0),
    (&[b"minf"], 0),
    (&[b"stbl"], 0),
    (&[b"stsd"], 8),
    (&[b"avc1", b"avc3"], 78),
    (&[b"avcC"], 0),
];
/// The size and the name of a box.
const HEADER: usize = 8;

/// `avcC`, the decoder settings of ISO/IEC 14496-15.
#[derive(Debug, Clone, PartialEq)]
struct Settings<'a> {
    profile: &'a [u8],
    sequence_sets: Vec<&'a [u8]>,
    picture_sets: Vec<&'a [u8]>,
    extension: &'a [u8],
}

impl<'a> Settings<'a> {
    fn read(bytes: &'a [u8]) -> Option<Self> {
        let (profile, rest) = bytes.split_at_checked(5)?;
        let (count, rest) = rest.split_first()?;
        let (sequence_sets, rest) = sets(count & 0x1f, rest)?;
        let (count, rest) = rest.split_first()?;
        let (picture_sets, extension) = sets(*count, rest)?;
        Some(Self {
            profile,
            sequence_sets,
            picture_sets,
            extension,
        })
    }

    /// `None` where there are more sets than it can count.
    fn write(&self) -> Option<Vec<u8>> {
        let mut bytes = self.profile.to_vec();
        let sequence_sets = u8::try_from(self.sequence_sets.len()).ok()?;
        for (count, sets) in [
            (
                (sequence_sets < 32).then_some(0xe0 | sequence_sets)?,
                &self.sequence_sets,
            ),
            (
                u8::try_from(self.picture_sets.len()).ok()?,
                &self.picture_sets,
            ),
        ] {
            bytes.push(count);
            for set in sets {
                bytes.extend(u16::try_from(set.len()).ok()?.to_be_bytes());
                bytes.extend(*set);
            }
        }
        bytes.extend(self.extension);
        Some(bytes)
    }
}

/// `count` sets, each after its length, and what follows them.
fn sets(count: u8, mut bytes: &[u8]) -> Option<(Vec<&[u8]>, &[u8])> {
    let mut sets = Vec::new();
    for _ in 0..count {
        let (length, rest) = bytes.split_first_chunk()?;
        let (set, rest) = rest.split_at_checked(u16::from_be_bytes(*length).into())?;
        sets.push(set);
        bytes = rest;
    }
    Some((sets, bytes))
}

/// The end of an MP4 file, which describes it.
struct Movie {
    file: File,
    place: u64,
    bytes: Vec<u8>,
    /// Where each of [`BOXES`] begins in `bytes`.
    boxes: Vec<usize>,
    settings: Range<usize>,
}

impl Movie {
    /// `None` where the file at `path` is not one FFmpeg wrote with H.264 in it.
    fn open(path: &Path) -> io::Result<Option<Self>> {
        let file = File::options().read(true).write(true).open(path)?;
        let length = file.metadata()?.len();
        let mut place = 0;
        while place < length {
            let mut header = [0; HEADER];
            file.read_exact_at(&mut header, place)?;
            let [a, b, c, d, name @ ..] = header;
            let size = match u32::from_be_bytes([a, b, c, d]) {
                1 => {
                    let mut size = [0; 8];
                    file.read_exact_at(&mut size, place + HEADER as u64)?;
                    u64::from_be_bytes(size)
                }
                size => size.into(),
            };
            let Some(end) = place.checked_add(size).filter(|_| size >= HEADER as u64) else {
                return Ok(None);
            };
            if &name == b"moov" {
                if end != length {
                    return Ok(None);
                }
                let mut bytes = vec![0; usize::try_from(size).map_err(io::Error::other)?];
                file.read_exact_at(&mut bytes, place)?;
                return Ok(find_settings(&bytes).map(|(boxes, settings)| Self {
                    file,
                    place,
                    bytes,
                    boxes,
                    settings,
                }));
            }
            place = end;
        }
        Ok(None)
    }

    fn settings(&self) -> Option<Settings<'_>> {
        Settings::read(&self.bytes[self.settings.clone()])
    }

    /// Give it these `settings`. The frames come before, so none moves.
    fn describe(mut self, settings: Vec<u8>) -> io::Result<()> {
        let (old, new) = (self.settings.len(), settings.len());
        for &start in &self.boxes {
            if let Some(size) = self.bytes[start..].first_chunk_mut::<4>() {
                let whole = u32::from_be_bytes(*size) as usize + new - old;
                *size = u32::try_from(whole)
                    .map_err(io::Error::other)?
                    .to_be_bytes();
            }
        }
        self.bytes.splice(self.settings, settings);
        self.file.write_all_at(&self.bytes, self.place)
    }
}

fn find_settings(movie: &[u8]) -> Option<(Vec<usize>, Range<usize>)> {
    let mut within = 0..movie.len();
    let mut boxes = Vec::new();
    for (names, before) in BOXES {
        let mut start = within.start;
        let end = loop {
            let header = movie.get(start..within.end)?.first_chunk::<HEADER>()?;
            let [a, b, c, d, name @ ..] = header;
            let size = u32::from_be_bytes([*a, *b, *c, *d]) as usize;
            let end = start.checked_add(size)?;
            if size < HEADER || end > within.end {
                return None;
            }
            if names.contains(&name) {
                break end;
            }
            start = end;
        };
        boxes.push(start);
        within = start + HEADER + before..end;
    }
    movie.get(within.clone())?;
    Some((boxes, within))
}

/// Give each of `pieces` the parameter sets of all. `false` where they cannot be
/// read or are too many.
pub(super) fn share(pieces: &[PathBuf]) -> io::Result<bool> {
    let mut movies = Vec::new();
    for piece in pieces {
        let Some(movie) = Movie::open(piece)? else {
            return Ok(false);
        };
        movies.push(movie);
    }
    let Some(shared) = shared(movies.iter().map(Movie::settings)) else {
        return Ok(false);
    };
    for (movie, settings) in movies.into_iter().zip(shared) {
        movie.describe(settings)?;
    }
    Ok(true)
}

/// Each of `told` with the sets of all.
fn shared<'a>(told: impl Iterator<Item = Option<Settings<'a>>>) -> Option<Vec<Vec<u8>>> {
    let told: Vec<_> = told.collect::<Option<_>>()?;
    let mut sequence_sets = Vec::new();
    let mut picture_sets = Vec::new();
    for one in &told {
        for (all, own) in [
            (&mut sequence_sets, &one.sequence_sets),
            (&mut picture_sets, &one.picture_sets),
        ] {
            for &set in own {
                if !all.contains(&set) {
                    all.push(set);
                }
            }
        }
    }
    let with_all = told.into_iter().map(|one| {
        let one = Settings {
            sequence_sets: sequence_sets.clone(),
            picture_sets: picture_sets.clone(),
            ..one
        };
        one.write()
    });
    with_all.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// High profile, 4.1, with an extension for its colors.
    const COPIED: &[u8] = &[
        1, 100, 0, 41, 255, 0xe1, 0, 3, 0x67, 1, 2, 1, 0, 2, 0x68, 3, 0xfd, 0xf8, 0xf8, 0,
    ];
    /// Main profile, which has none.
    const ENCODED: &[u8] = &[1, 77, 0, 40, 255, 0xe1, 0, 2, 0x67, 9, 1, 0, 2, 0x68, 7];

    #[test]
    fn every_piece_tells_all_parameter_sets() {
        let told = [ENCODED, COPIED, ENCODED].map(Settings::read);
        let shared = shared(told.into_iter()).unwrap();
        let sets = [
            0xe2, 0, 2, 0x67, 9, 0, 3, 0x67, 1, 2, 2, 0, 2, 0x68, 7, 0, 2, 0x68, 3,
        ];
        let encoded = [&ENCODED[..5], &sets].concat();
        let copied = [&COPIED[..5], &sets, &COPIED[16..]].concat();
        assert_eq!(shared, [encoded.clone(), copied, encoded]);
    }

    #[test]
    fn torn_settings_are_refused() {
        for length in 0..16 {
            assert_eq!(Settings::read(&COPIED[..length]), None, "{length}");
        }
        for size in [0, 7, 9, u32::MAX] {
            let movie = [&size.to_be_bytes()[..], b"moov"].concat();
            assert_eq!(find_settings(&movie), None, "{size}");
        }
    }
}
