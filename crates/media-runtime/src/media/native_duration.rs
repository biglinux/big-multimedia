//! Native container duration parsers (MP4/MOV, Matroska/WebM).
//! For a file ffprobe names no duration of.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

/// `None` for unsupported formats or parse failures.
pub(crate) fn fast_read_duration(path: &str) -> Option<f64> {
    let ext = big_media_components::media::files::extension(path)?;
    let read_duration: fn(&mut File, u64) -> Option<f64> = match ext.as_str() {
        "mp4" | "m4v" | "mov" | "3gp" => mp4_duration,
        "mkv" | "webm" => mkv_duration,
        _ => return None,
    };
    // A plain file only: a pipe named like a video would never answer.
    let mut file =
        big_os_kit::file_io::open_regular(&big_media_engines::url::media_path(path)).ok()?;
    let file_size = file.metadata().ok()?.len();
    read_duration(&mut file, file_size)
}

// ISO BMFF: MP4, MOV, M4V, 3GP.

struct AtomHeader {
    atom_type: [u8; 4],
    data_offset: u64,
    next_pos: u64,
}

fn read_atom_header(
    f: &mut (impl Read + Seek),
    pos: u64,
    container_end: u64,
) -> Option<AtomHeader> {
    if pos.checked_add(8)? > container_end {
        return None;
    }
    f.seek(SeekFrom::Start(pos)).ok()?;
    let mut buf = [0_u8; 8];
    f.read_exact(&mut buf).ok()?;
    let size32 = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]);
    let mut atom_type = [0_u8; 4];
    atom_type.copy_from_slice(&buf[4..8]);
    let (real_size, header_bytes) = if size32 == 1 {
        let mut ext = [0_u8; 8];
        f.read_exact(&mut ext).ok()?;
        (u64::from_be_bytes(ext), 16_u64)
    } else if size32 == 0 {
        (container_end.checked_sub(pos)?, 8_u64)
    } else {
        (u64::from(size32), 8_u64)
    };
    // Reject pathological size: < header or overflows past container. Fuzz
    // input `0:0:0:1, FF×12` triggers next_pos overflow without these guards.
    if real_size < header_bytes {
        return None;
    }
    let next_pos = pos.checked_add(real_size)?;
    if next_pos > container_end {
        return None;
    }
    Some(AtomHeader {
        atom_type,
        data_offset: pos.checked_add(header_bytes)?,
        next_pos,
    })
}

/// Atoms looked at in one container. A real file has a few dozen, and a damaged
/// one can be made of nothing but 8-byte atoms.
const MAX_ATOMS: usize = 1024;

fn find_atom(
    f: &mut (impl Read + Seek),
    start: u64,
    end: u64,
    target: [u8; 4],
) -> Option<AtomHeader> {
    let mut pos = start;
    for _ in 0..MAX_ATOMS {
        let atom = read_atom_header(f, pos, end)?;
        if atom.atom_type == target {
            return Some(atom);
        }
        pos = atom.next_pos;
    }
    None
}

/// v0: 32-bit fields → timescale at +12. v1: 64-bit duration → timescale at +20.
fn parse_mvhd_duration(f: &mut (impl Read + Seek), mvhd_payload_offset: u64) -> Option<f64> {
    f.seek(SeekFrom::Start(mvhd_payload_offset)).ok()?;
    let mut version_buf = [0_u8; 1];
    f.read_exact(&mut version_buf).ok()?;
    match version_buf[0] {
        0 => read_mvhd_payload(f, mvhd_payload_offset + 12, 4),
        1 => read_mvhd_payload(f, mvhd_payload_offset + 20, 8),
        _ => None,
    }
}

fn read_mvhd_payload(
    f: &mut (impl Read + Seek),
    timescale_offset: u64,
    duration_bytes: u64,
) -> Option<f64> {
    f.seek(SeekFrom::Start(timescale_offset)).ok()?;
    let mut ts_buf = [0_u8; 4];
    f.read_exact(&mut ts_buf).ok()?;
    let timescale = f64::from(u32::from_be_bytes(ts_buf));
    // An all-ones duration is the format's "unknown".
    let duration = match duration_bytes {
        4 => {
            let mut buf = [0_u8; 4];
            f.read_exact(&mut buf).ok()?;
            match u32::from_be_bytes(buf) {
                u32::MAX => return None,
                ticks => f64::from(ticks),
            }
        }
        8 => {
            let mut buf = [0_u8; 8];
            f.read_exact(&mut buf).ok()?;
            match u64::from_be_bytes(buf) {
                u64::MAX => return None,
                ticks => ticks as f64,
            }
        }
        _ => return None,
    };
    // A fragmented MP4 leaves the movie duration 0 and puts the length in
    // its fragments: unknown here, not zero.
    if timescale > 0.0 && duration > 0.0 {
        Some(duration / timescale)
    } else {
        None
    }
}

fn mp4_duration(f: &mut (impl Read + Seek), file_size: u64) -> Option<f64> {
    let moov = find_atom(f, 0, file_size, *b"moov")?;
    let mvhd = find_atom(f, moov.data_offset, moov.next_pos, *b"mvhd")?;
    parse_mvhd_duration(f, mvhd.data_offset)
}

// EBML: Matroska, WebM.

const EBML_HEADER_ID: u32 = 0x1A45_DFA3;
const SEGMENT_ID: u32 = 0x1853_8067;
const MATROSKA_METADATA_ELEMENT_ID: u32 = 0x1549_A966;
const TIMESTAMP_SCALE_ID: u32 = 0x2A_D7B1;
const DURATION_ID: u32 = 0x4489;
/// EBML spec default: 1e6 ns per timestamp tick.
const DEFAULT_TIMESTAMP_SCALE: u64 = 1_000_000;
/// Real files store Info near the start; cap to 1 MiB against pathological inputs.
const MATROSKA_METADATA_SEARCH_LIMIT_BYTES: u64 = 1_048_576;

pub(super) fn ebml_read_vint(f: &mut impl Read) -> Option<(u64, u8)> {
    let mut first = [0_u8; 1];
    f.read_exact(&mut first).ok()?;
    let b = first[0];
    if b == 0 {
        return None;
    }
    let len = b.leading_zeros() as u8 + 1;
    if len > 8 {
        return None;
    }
    let mask = if len < 8 { 0xFF_u8 >> len } else { 0_u8 };
    let mut val = u64::from(b & mask);
    for _ in 1..len {
        let mut next = [0_u8; 1];
        f.read_exact(&mut next).ok()?;
        val = (val << 8) | u64::from(next[0]);
    }
    Some((val, len))
}

pub(super) fn ebml_read_id(f: &mut impl Read) -> Option<(u32, u8)> {
    let mut first = [0_u8; 1];
    f.read_exact(&mut first).ok()?;
    let b = first[0];
    if b == 0 {
        return None;
    }
    let len = b.leading_zeros() as u8 + 1;
    if len > 4 {
        return None;
    }
    let mut val = u32::from(b);
    for _ in 1..len {
        let mut next = [0_u8; 1];
        f.read_exact(&mut next).ok()?;
        val = (val << 8) | u32::from(next[0]);
    }
    Some((val, len))
}

/// On success the cursor sits on the first byte of Segment contents.
pub(super) fn seek_to_matroska_segment_payload(f: &mut (impl Read + Seek)) -> Option<()> {
    let (header_id, _) = ebml_read_id(f)?;
    if header_id != EBML_HEADER_ID {
        return None;
    }
    let (header_size, _) = ebml_read_vint(f)?;
    f.seek(SeekFrom::Current(header_size as i64)).ok()?;

    let (seg_id, _) = ebml_read_id(f)?;
    if seg_id != SEGMENT_ID {
        return None;
    }
    let (_seg_size, _) = ebml_read_vint(f)?;
    Some(())
}

/// Other sizes → `None`.
fn read_ebml_float(f: &mut impl Read, size: u64) -> Option<f64> {
    match size {
        4 => {
            let mut buf = [0_u8; 4];
            f.read_exact(&mut buf).ok()?;
            Some(f64::from(f32::from_be_bytes(buf)))
        }
        8 => {
            let mut buf = [0_u8; 8];
            f.read_exact(&mut buf).ok()?;
            Some(f64::from_be_bytes(buf))
        }
        _ => None,
    }
}

/// Right-aligned in the destination buffer; size must be 1..=8.
fn read_ebml_uint(f: &mut impl Read, size: u64) -> Option<u64> {
    if size == 0 || size > 8 {
        return None;
    }
    let mut buf = [0_u8; 8];
    f.read_exact(&mut buf[8 - size as usize..]).ok()?;
    Some(u64::from_be_bytes(buf))
}

/// Returns `(duration_ticks, scale_ns)`.
fn parse_matroska_metadata_children(
    f: &mut (impl Read + Seek),
    matroska_metadata_end: u64,
) -> Option<(f64, u64)> {
    let mut duration: Option<f64> = None;
    let mut timestamp_scale = DEFAULT_TIMESTAMP_SCALE;
    while f.stream_position().ok()? < matroska_metadata_end {
        let (child_id, _) = ebml_read_id(f)?;
        let (child_size, _) = ebml_read_vint(f)?;
        let child_payload_pos = f.stream_position().ok()?;
        match child_id {
            TIMESTAMP_SCALE_ID => {
                if let Some(v) = read_ebml_uint(f, child_size) {
                    timestamp_scale = v;
                }
            }
            DURATION_ID => {
                duration = read_ebml_float(f, child_size);
            }
            _ => {}
        }
        f.seek(SeekFrom::Start(child_payload_pos + child_size))
            .ok()?;
    }
    duration.map(|d| (d, timestamp_scale))
}

fn find_matroska_metadata_and_parse(f: &mut (impl Read + Seek), limit: u64) -> Option<(f64, u64)> {
    while f.stream_position().ok()? < limit {
        let pos_before = f.stream_position().ok()?;
        let (eid, _) = ebml_read_id(f)?;
        let (esize, _) = ebml_read_vint(f)?;
        let element_payload_pos = f.stream_position().ok()?;

        if eid == MATROSKA_METADATA_ELEMENT_ID {
            return parse_matroska_metadata_children(f, element_payload_pos + esize);
        }
        if esize == 0 || pos_before + esize >= limit {
            return None;
        }
        f.seek(SeekFrom::Start(element_payload_pos + esize)).ok()?;
    }
    None
}

fn mkv_duration(f: &mut (impl Read + Seek), file_size: u64) -> Option<f64> {
    seek_to_matroska_segment_payload(f)?;
    let segment_payload_start = f.stream_position().ok()?;
    let search_limit = std::cmp::min(
        segment_payload_start + MATROSKA_METADATA_SEARCH_LIMIT_BYTES,
        file_size,
    );

    let (duration, scale) = find_matroska_metadata_and_parse(f, search_limit)?;
    let seconds = duration * scale as f64 / 1_000_000_000.0;
    // Duration is a float above zero; NaN, infinity or a zero scale is a broken file.
    (seconds.is_finite() && seconds > 0.0).then_some(seconds)
}

/// Reads the duration of in-memory container bytes, MP4 when `mp4`, else
/// Matroska. The fuzz targets' entry to the private parsers.
#[cfg(fuzzing)]
#[doc(hidden)]
pub fn fuzz_read_duration(bytes: &[u8], mp4: bool) -> Option<f64> {
    let size = u64::try_from(bytes.len()).ok()?;
    let mut cursor = std::io::Cursor::new(bytes);
    if mp4 {
        mp4_duration(&mut cursor, size)
    } else {
        mkv_duration(&mut cursor, size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_temp(name: &str, bytes: &[u8]) -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        (dir, path.to_str().unwrap().to_owned())
    }

    /// A `moov` past the cap stands for the walk of a damaged file, which would
    /// go on to its end.
    #[test]
    fn atom_walk_is_bounded() {
        let minimal = |count: usize| {
            let mut bytes = [0, 0, 0, 8, b'f', b'r', b'e', b'e'].repeat(count);
            bytes.extend([0, 0, 0, 8, b'm', b'o', b'o', b'v']);
            bytes
        };
        for (count, found) in [(MAX_ATOMS - 1, true), (MAX_ATOMS, false)] {
            let bytes = minimal(count);
            let end = bytes.len() as u64;
            let atom = find_atom(&mut std::io::Cursor::new(bytes), 0, end, *b"moov");
            assert_eq!(atom.is_some(), found);
        }
    }

    #[test]
    fn mp4_duration_from_mvhd() {
        // moov { mvhd v0: timescale 1000, duration 5000 }
        let mut mvhd = vec![0_u8; 12];
        mvhd.extend_from_slice(&1000_u32.to_be_bytes());
        mvhd.extend_from_slice(&5000_u32.to_be_bytes());
        let mut file = Vec::new();
        file.extend_from_slice(&(16 + mvhd.len() as u32).to_be_bytes());
        file.extend_from_slice(b"moov");
        file.extend_from_slice(&(8 + mvhd.len() as u32).to_be_bytes());
        file.extend_from_slice(b"mvhd");
        file.extend_from_slice(&mvhd);
        let (_dir, path) = write_temp("clip.mp4", &file);
        assert_eq!(fast_read_duration(&path), Some(5.0));
    }

    #[test]
    fn mkv_duration_from_info() {
        let file = [
            &[0x1A, 0x45, 0xDF, 0xA3, 0x80][..],         // EBML header, empty
            &[0x18, 0x53, 0x80, 0x67, 0x91],             // Segment, 17 bytes
            &[0x15, 0x49, 0xA9, 0x66, 0x8C],             // Info, 12 bytes
            &[0x2A, 0xD7, 0xB1, 0x81, 0x01],             // TimestampScale 1 ns
            &[0x44, 0x89, 0x84, 0x4E, 0x6E, 0x6B, 0x28], // Duration 1e9 ticks
        ]
        .concat();
        let (_dir, path) = write_temp("clip.mkv", &file);
        assert_eq!(fast_read_duration(&path), Some(1.0));
    }

    #[test]
    fn truncated_mp4_has_no_duration() {
        let (_dir, path) = write_temp("clip.mp4", b"\0\0\0\x10moov");
        assert!(fast_read_duration(&path).is_none());
    }

    #[test]
    fn unsupported_extension_returns_none() {
        assert!(fast_read_duration("test.txt").is_none());
        assert!(fast_read_duration("noext").is_none());
    }

    fn read_mp4(bytes: &[u8]) -> Option<f64> {
        mp4_duration(&mut std::io::Cursor::new(bytes), bytes.len() as u64)
    }

    fn read_mkv(bytes: &[u8]) -> Option<f64> {
        mkv_duration(&mut std::io::Cursor::new(bytes), bytes.len() as u64)
    }

    /// A box with a 32-bit size (ISO/IEC 14496-12, 4.2).
    fn atom(kind: [u8; 4], payload: &[u8]) -> Vec<u8> {
        let size = u32::try_from(8 + payload.len()).unwrap();
        [&size.to_be_bytes()[..], &kind, payload].concat()
    }

    /// A box whose size32 is 1 and whose real size follows as a `largesize`.
    fn large_atom(kind: [u8; 4], payload: &[u8]) -> Vec<u8> {
        let size = 16 + payload.len() as u64;
        [
            &1_u32.to_be_bytes()[..],
            &kind,
            &size.to_be_bytes(),
            payload,
        ]
        .concat()
    }

    /// A whole `mvhd` (8.2.2): version and flags, two times, timescale and
    /// duration, then 80 bytes of rate, volume, matrix and next track id.
    fn mvhd(timescale: u32, duration: u64, version: u8) -> Vec<u8> {
        let mut payload = vec![version, 0, 0, 0];
        if version == 1 {
            payload.extend_from_slice(&[0; 16]);
            payload.extend_from_slice(&timescale.to_be_bytes());
            payload.extend_from_slice(&duration.to_be_bytes());
        } else {
            payload.extend_from_slice(&[0; 8]);
            payload.extend_from_slice(&timescale.to_be_bytes());
            payload.extend_from_slice(&u32::try_from(duration).unwrap().to_be_bytes());
        }
        payload.extend_from_slice(&[0; 80]);
        atom(*b"mvhd", &payload)
    }

    #[test]
    fn mvhd_versions_give_seconds() {
        let ftyp = atom(*b"ftyp", b"isom\0\0\x02\0isomiso2");
        let v0 = [ftyp.clone(), atom(*b"moov", &mvhd(600, 1500, 0))].concat();
        assert_eq!(read_mp4(&v0), Some(2.5));
        // 2^33 ticks only fit the 64-bit field: 8_589_934_592 / 90_000 s.
        let v1 = [ftyp, atom(*b"moov", &mvhd(90_000, 1 << 33, 1))].concat();
        assert_eq!(read_mp4(&v1), Some(8_589_934_592.0 / 90_000.0));
    }

    #[test]
    fn mvhd_box_sizes_found() {
        let moov = mvhd(1000, 7000, 0);
        let large = [large_atom(*b"free", &[0; 5]), large_atom(*b"moov", &moov)].concat();
        assert_eq!(read_mp4(&large), Some(7.0));
        // size32 == 0: the box runs to the end of the file.
        let to_end = [
            atom(*b"free", &[]),
            0_u32.to_be_bytes().to_vec(),
            b"moov".to_vec(),
            moov,
        ]
        .concat();
        assert_eq!(read_mp4(&to_end), Some(7.0));
    }

    #[test]
    fn mvhd_unknown_duration_refused() {
        // 8.2.2.3: a duration that cannot be determined is all ones.
        let v0 = atom(*b"moov", &mvhd(1000, u64::from(u32::MAX), 0));
        let v1 = atom(*b"moov", &mvhd(1000, u64::MAX, 1));
        assert_eq!(read_mp4(&v0), None);
        assert_eq!(read_mp4(&v1), None);
    }

    /// An EBML element with a one-byte size (payload under 127 bytes).
    fn element(id: &[u8], payload: &[u8]) -> Vec<u8> {
        let size = 0x80 | u8::try_from(payload.len()).unwrap();
        [id, &[size], payload].concat()
    }

    /// EBML header with its DocType, a Segment holding a SeekHead to skip,
    /// then Info with the given children.
    fn matroska(info_children: &[u8]) -> Vec<u8> {
        let header = element(
            &[0x1A, 0x45, 0xDF, 0xA3],
            &element(&[0x42, 0x82], b"matroska"),
        );
        let seek_head = element(&[0x11, 0x4D, 0x9B, 0x74], &[0xEC, 0x81, 0x00]);
        let info_element = element(&[0x15, 0x49, 0xA9, 0x66], info_children);
        let segment = element(
            &[0x18, 0x53, 0x80, 0x67],
            &[seek_head, info_element].concat(),
        );
        [header, segment].concat()
    }

    fn float32_duration(ticks: f32) -> Vec<u8> {
        element(&[0x44, 0x89], &ticks.to_be_bytes())
    }

    fn float64_duration(ticks: f64) -> Vec<u8> {
        element(&[0x44, 0x89], &ticks.to_be_bytes())
    }

    #[test]
    fn matroska_durations_give_seconds() {
        // No TimestampScale: the default 1_000_000 ns per tick.
        assert_eq!(read_mkv(&matroska(&float32_duration(2500.0))), Some(2.5));
        // TimestampScale 100_000 ns (0x0186A0) after the Duration.
        let info_children = [
            float64_duration(54_321.0),
            element(&[0x2A, 0xD7, 0xB1], &[0x01, 0x86, 0xA0]),
        ]
        .concat();
        assert_eq!(read_mkv(&matroska(&info_children)), Some(5.4321));
    }

    #[test]
    fn matroska_invalid_durations_refused() {
        // Matroska's Duration is a float greater than zero.
        for ticks in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1000.0, 0.0] {
            assert_eq!(
                read_mkv(&matroska(&float64_duration(ticks))),
                None,
                "{ticks}"
            );
        }
        for ticks in [f32::NAN, f32::INFINITY, -1000.0] {
            assert_eq!(
                read_mkv(&matroska(&float32_duration(ticks))),
                None,
                "{ticks}"
            );
        }
    }
}
