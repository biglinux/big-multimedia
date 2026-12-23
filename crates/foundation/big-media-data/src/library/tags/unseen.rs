//! What a song holds that neither lofty nor ffprobe shows, for the edit that
//! would lose it without a word.

use std::collections::HashSet;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use lofty::file::FileType;

use crate::error::{Error, Result};

/// The frames lofty joins into one date.
pub(super) const DATE_FRAMES: [&str; 8] =
    ["TYER", "TDAT", "TIME", "TDRC", "TYE", "TDA", "TIM", "TRD"];

/// Larger than any tag a person's song holds.
const MAX_MATROSKA_TAGS_BYTES: u64 = 16 << 20;

/// How many ID3v2 frames with something in them the file at `path` holds,
/// without those of the date; `None` without such a tag.
pub(super) fn id3v2_frames(path: &Path, kind: FileType) -> Result<Option<usize>> {
    let song = &mut BufReader::new(File::open(path)?);
    let Some(start) = id3v2_start(song, kind)? else {
        return Ok(None);
    };
    song.seek(SeekFrom::Start(start))?;
    let mut header = [0; 10];
    song.read_exact(&mut header)?;
    let [b'I', b'D', b'3', version, _, flags, size @ ..] = header else {
        return Ok(None);
    };
    // At most 256 MiB, by the size's own format.
    let mut tag = vec![0; synchsafe(size) as usize];
    song.read_exact(&mut tag)?;
    if flags & 0x80 != 0 && version < 4 {
        let mut after_ff = false;
        tag.retain(|&byte| {
            let stuffed = after_ff && byte == 0;
            after_ff = byte == 0xff;
            !stuffed
        });
    }
    let mut rest = &tag[..];
    if flags & 0x40 != 0
        && let Some((size, _)) = rest.split_first_chunk()
    {
        let extended = match version {
            3 => u64::from(u32::from_be_bytes(*size)) + 4,
            _ => synchsafe(*size),
        };
        rest = skip(rest, extended);
    }
    let mut frames = 0;
    loop {
        let (name, size, content) = if version == 2 {
            let Some((&[a, b, c, x, y, z], content)) = rest.split_first_chunk() else {
                break;
            };
            let size = u32::from_be_bytes([0, x, y, z]);
            (vec![a, b, c], u64::from(size), content)
        } else {
            let Some((&[a, b, c, d, size @ .., _, _], content)) = rest.split_first_chunk::<10>()
            else {
                break;
            };
            let size = match version {
                3 => u64::from(u32::from_be_bytes(size)),
                _ => synchsafe(size),
            };
            (vec![a, b, c, d], size, content)
        };
        if name[0] == 0 {
            break;
        }
        if size > 0 && !DATE_FRAMES.iter().any(|date| date.as_bytes() == name) {
            frames += 1;
        }
        rest = skip(content, size);
    }
    Ok(Some(frames))
}

fn skip(bytes: &[u8], count: u64) -> &[u8] {
    let count = usize::try_from(count).unwrap_or(usize::MAX);
    bytes.get(count..).unwrap_or_default()
}

/// Four bytes of seven bits each.
fn synchsafe(size: [u8; 4]) -> u64 {
    size.iter()
        .fold(0, |value, &byte| value << 7 | u64::from(byte & 0x7f))
}

/// Where the ID3v2 tag begins in a file of `kind`.
fn id3v2_start(song: &mut BufReader<File>, kind: FileType) -> Result<Option<u64>> {
    match kind {
        FileType::Dsf => {
            let mut pointer = [0; 8];
            song.seek(SeekFrom::Start(20))?;
            song.read_exact(&mut pointer)?;
            let start = u64::from_le_bytes(pointer);
            Ok((start != 0).then_some(start))
        }
        FileType::Wav | FileType::Aiff => {
            let mut at = 12;
            loop {
                let mut chunk = [0; 8];
                song.seek(SeekFrom::Start(at))?;
                match song.read_exact(&mut chunk) {
                    Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
                    read => read?,
                }
                let [a, b, c, d, size @ ..] = chunk;
                if [a, b, c, d].eq_ignore_ascii_case(b"ID3 ") {
                    return Ok(Some(at + 8));
                }
                let size = if kind == FileType::Wav {
                    u32::from_le_bytes(size)
                } else {
                    u32::from_be_bytes(size)
                };
                at += 8 + u64::from(size).next_multiple_of(2);
            }
        }
        _ => Ok(Some(0)),
    }
}

/// Refuse a Matroska song whose tags ffmpeg would not all copy: a binary one,
/// one inside another, one for a level such as the album or the movement, or
/// two of one name for the same part of the file.
pub(super) fn check_matroska(path: &Path) -> Result<()> {
    const SEGMENT: u64 = 0x1853_8067;
    const TAGS: u64 = 0x1254_c367;
    let song = &mut BufReader::new(File::open(path)?);
    let end = song.get_ref().metadata()?.len();
    let mut named = HashSet::new();
    loop {
        let at = song.stream_position()?;
        if at >= end {
            return Ok(());
        }
        let (id, size) = element(song)?;
        match (id, size) {
            (SEGMENT, _) => {}
            (TAGS, Some(size)) if size <= MAX_MATROSKA_TAGS_BYTES => {
                let mut tags = vec![0; size as usize];
                song.read_exact(&mut tags)?;
                check_matroska_tags(&tags, &mut named)?;
            }
            (_, Some(size)) if id != TAGS => {
                song.seek(SeekFrom::Current(
                    size.try_into().map_err(|_| unreadable())?,
                ))?;
            }
            // A live recording gives its parts no size.
            _ => return Err(unreadable()),
        }
    }
}

fn unreadable() -> Error {
    Error::internal("the tags of this Matroska file cannot be checked")
}

/// `named` collects the names met, each after the part of the file it is for.
fn check_matroska_tags(tags: &[u8], named: &mut HashSet<Vec<u8>>) -> Result<()> {
    const TAG: u64 = 0x7373;
    const TARGETS: u64 = 0x63c0;
    /// Track, edition, chapter and attachment.
    const TARGET_IDS: [u64; 4] = [0x63c5, 0x63c9, 0x63c4, 0x63c6];
    const LEVEL: u64 = 0x68ca;
    /// The level of a tag that names none.
    const DEFAULT_LEVEL: u8 = 50;
    const LEVEL_NAME: u64 = 0x63ca;
    const SIMPLE_TAG: u64 = 0x67c8;
    const NAME: u64 = 0x45a3;
    const LANGUAGE: u64 = 0x447a;
    const BINARY: u64 = 0x4485;
    for (_, tag) in children(tags)?.into_iter().filter(|(id, _)| *id == TAG) {
        let tag = children(tag)?;
        let mut target = Vec::new();
        for (_, targets) in tag.iter().filter(|(id, _)| *id == TARGETS) {
            for (id, value) in children(targets)? {
                let zeros = value.iter().take_while(|&&byte| byte == 0).count();
                let level_kept = matches!(value[zeros..], [] | [DEFAULT_LEVEL]);
                if id == LEVEL_NAME || id == LEVEL && !level_kept {
                    return Err(would_lose());
                }
                // Zero means every part, as no target does.
                if TARGET_IDS.contains(&id) && value.iter().any(|&byte| byte != 0) {
                    target.extend(id.to_be_bytes());
                    target.extend(value);
                }
            }
        }
        for (_, simple) in tag.iter().filter(|(id, _)| *id == SIMPLE_TAG) {
            let mut key = target.clone();
            for (id, value) in children(simple)? {
                match id {
                    SIMPLE_TAG | BINARY => return Err(would_lose()),
                    NAME => {
                        key.push(0);
                        key.extend(value.to_ascii_uppercase());
                    }
                    LANGUAGE if value != b"und" => {
                        key.push(1);
                        key.extend(value);
                    }
                    _ => {}
                }
            }
            if !named.insert(key) {
                return Err(would_lose());
            }
        }
    }
    Ok(())
}

pub(super) fn would_lose() -> Error {
    Error::internal("this file would lose other tags")
}

/// The elements side by side in `bytes`, each its id and content.
fn children(mut bytes: &[u8]) -> Result<Vec<(u64, &[u8])>> {
    let mut found = Vec::new();
    while !bytes.is_empty() {
        let (id, size) = element(&mut bytes)?;
        let size = size.and_then(|size| usize::try_from(size).ok());
        let split = size.and_then(|size| bytes.split_at_checked(size));
        let (content, rest) = split.ok_or_else(unreadable)?;
        found.push((id, content));
        bytes = rest;
    }
    Ok(found)
}

/// The id and the size of the EBML element that starts here, `None` for a size
/// left open.
fn element(reader: &mut impl Read) -> Result<(u64, Option<u64>)> {
    let (id, _) = variable_number(reader)?;
    let (size, bits) = variable_number(reader)?;
    let size = size ^ 1 << bits;
    Ok((id, (size != (1 << bits) - 1).then_some(size)))
}

/// An EBML number with its length mark, and the bits below the mark.
fn variable_number(reader: &mut impl Read) -> Result<(u64, u32)> {
    let mut bytes = [0; 8];
    reader.read_exact(&mut bytes[..1])?;
    let more = bytes[0].leading_zeros() as usize;
    let rest = bytes.get_mut(1..=more).ok_or_else(unreadable)?;
    reader.read_exact(rest)?;
    let number = bytes[..=more]
        .iter()
        .fold(0, |value, &byte| value << 8 | u64::from(byte));
    Ok((number, 7 * (more as u32 + 1)))
}
