//! What an opened file may make mpv open besides itself.
//!
//! mpv knows a list by its content, whatever its name: a text named `film.mp4`
//! would send this computer to the address it holds, and yt-dlp after it. Only
//! a target that says what it is follows what it names.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use big_media_components::media::files::{PLAYLIST_EXTENSIONS, extension};
use big_media_engines::url::media_path;

use super::native_duration::{ebml_read_id, ebml_read_vint, seek_to_matroska_segment_payload};

/// Who may name the other files and addresses a target opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum References {
    /// Nobody: a file of one song or film.
    Refused,
    /// The address itself: a stream comes in pieces, a page leads to its video.
    Address,
    /// A list, folder, disc or archive on this computer, or a film in several files.
    LocalFile,
}

/// Lists mpv reads besides the playlists of the program, by the name the
/// person saw when opening one.
const LIST_EXTENSIONS: [&str; 4] = ["cue", "edl", "mpd", "strm"];

/// First bytes of the archives and disc indexes mpv reads.
const CONTAINER_STARTS: [&[u8]; 6] = [
    b"PK\x03\x04",
    b"Rar!\x1A\x07",
    b"7z\xBC\xAF\x27\x1C",
    b"DVDVIDEO-VMG",
    b"DVDAUDIO-AMG",
    b"MOBJ",
];

const EBML_START: &[u8] = b"\x1A\x45\xDF\xA3";

/// The references of `target`, a path or an address as mpv names what it
/// opens. Blocking: reads the start of a file.
pub(crate) fn references_of(target: &str) -> References {
    if let Some((scheme, _)) = target.split_once("://")
        && !scheme.eq_ignore_ascii_case("file")
    {
        // A member of an archive is a file like any other.
        return if scheme.eq_ignore_ascii_case("archive") {
            References::Refused
        } else {
            References::Address
        };
    }
    let path = media_path(target);
    if path.is_dir() || is_list(&path) || holds_others(&path).unwrap_or(false) {
        References::LocalFile
    } else {
        References::Refused
    }
}

fn is_list(path: &Path) -> bool {
    extension(path).is_some_and(|ext| {
        PLAYLIST_EXTENSIONS.contains(&ext.as_str()) || LIST_EXTENSIONS.contains(&ext.as_str())
    })
}

/// Whether the file at `path` starts as an archive, a disc or a Matroska film
/// that may go on in other files. None of these starts as a text does.
fn holds_others(path: &Path) -> Option<bool> {
    let mut file = big_os_kit::file_io::open_regular(path).ok()?;
    let mut start = [0; 16];
    file.read_exact(&mut start).ok()?;
    if start.starts_with(EBML_START) {
        file.rewind().ok()?;
        return Some(may_order_chapters(&mut std::io::BufReader::new(file)));
    }
    Some(
        CONTAINER_STARTS
            .iter()
            .any(|known| start.starts_with(known))
            || is_disc_image(&mut file, &start),
    )
}

/// An ISO 9660 or UDF image. Its first 32 KiB are free for any use: a text
/// there would be read as a list where the disc behind it does not open.
fn is_disc_image(file: &mut (impl Read + Seek), start: &[u8]) -> bool {
    let mut descriptor = [0; 5];
    start.first() == Some(&0)
        && file.seek(SeekFrom::Start(0x8001)).is_ok()
        && file.read_exact(&mut descriptor).is_ok()
        && matches!(&descriptor, b"CD001" | b"BEA01")
}

const SEEK_HEAD_ID: u32 = 0x114D_9B74;
const CHAPTERS_ID: u32 = 0x1043_A770;
const CLUSTER_ID: u32 = 0x1F43_B675;
/// `EditionFlagOrdered`.
const ORDERED_FLAG_ID: [u8; 2] = [0x45, 0xDD];
/// Elements before the first cluster, and bytes of the ones read whole.
const MAX_HEADER_ELEMENTS: usize = 1_000;
const MAX_HEADER_BYTES: u64 = 1024 * 1024;

/// Whether the Matroska film in `file` may have ordered chapters, the only
/// ones that name other files. Chapters kept after the film are not looked up:
/// they and a header that cannot be read count as ordered.
fn may_order_chapters(file: &mut (impl Read + Seek)) -> bool {
    orders_chapters(file).unwrap_or(true)
}

fn orders_chapters(file: &mut (impl Read + Seek)) -> Option<bool> {
    seek_to_matroska_segment_payload(file)?;
    let mut kept_further_on = false;
    for _ in 0..MAX_HEADER_ELEMENTS {
        let (id, _) = ebml_read_id(file)?;
        let (size, _) = ebml_read_vint(file)?;
        let end = file.stream_position().ok()?.checked_add(size)?;
        match id {
            CHAPTERS_ID => {
                return Some(header_element(file, size)?.windows(4).any(|bytes| {
                    bytes.starts_with(&ORDERED_FLAG_ID) && !bytes.ends_with(&[0x81, 0])
                }));
            }
            SEEK_HEAD_ID => {
                let index = header_element(file, size)?;
                kept_further_on |= [CHAPTERS_ID, SEEK_HEAD_ID]
                    .map(u32::to_be_bytes)
                    .iter()
                    .any(|id| index.windows(4).any(|bytes| bytes == id));
            }
            CLUSTER_ID => return Some(kept_further_on),
            _ => {}
        }
        file.seek(SeekFrom::Start(end)).ok()?;
    }
    None
}

fn header_element(file: &mut impl Read, size: u64) -> Option<Vec<u8>> {
    if size > MAX_HEADER_BYTES {
        return None;
    }
    let mut bytes = vec![0; usize::try_from(size).ok()?];
    file.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

/// The fuzz target's entry to the private parser.
#[cfg(fuzzing)]
#[doc(hidden)]
pub fn fuzz_may_order_chapters(bytes: &[u8]) -> bool {
    may_order_chapters(&mut std::io::Cursor::new(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn element(id: &[u8], payload: &[u8]) -> Vec<u8> {
        let size = 0x1000_0000 | u32::try_from(payload.len()).unwrap();
        [id, &size.to_be_bytes(), payload].concat()
    }

    /// A Matroska file with `parts` before its first cluster.
    fn matroska(parts: &[Vec<u8>]) -> Vec<u8> {
        let cluster = element(&CLUSTER_ID.to_be_bytes(), &[0; 8]);
        let segment = [parts.concat(), cluster].concat();
        [
            element(EBML_START, &[]),
            element(&[0x18, 0x53, 0x80, 0x67], &segment),
        ]
        .concat()
    }

    fn chapters(ordered_flag: &[u8]) -> Vec<u8> {
        let edition = element(&[0x45, 0xB9], ordered_flag);
        element(&CHAPTERS_ID.to_be_bytes(), &edition)
    }

    fn index_of(id: u32) -> Vec<u8> {
        let entry = element(&[0x53, 0xAB], &id.to_be_bytes());
        element(&SEEK_HEAD_ID.to_be_bytes(), &element(&[0x4D, 0xBB], &entry))
    }

    #[test]
    fn only_ordered_chapters_name_other_files() {
        let tracks = element(&[0x16, 0x54, 0xAE, 0x6B], &[0; 40]);
        let front = |flag: &[u8]| vec![index_of(CHAPTERS_ID), tracks.clone(), chapters(flag)];
        for (label, parts, expected) in [
            ("no chapters", vec![tracks.clone()], false),
            ("an index of tracks", vec![index_of(0x1654_AE6B)], false),
            ("plain chapters", front(&[]), false),
            ("flag at 0", front(&[0x45, 0xDD, 0x81, 0]), false),
            ("flag at 1", front(&[0x45, 0xDD, 0x81, 1]), true),
            ("flag in two bytes", front(&[0x45, 0xDD, 0x82, 0, 1]), true),
            ("chapters at the end", vec![index_of(CHAPTERS_ID)], true),
        ] {
            let file = matroska(&parts);
            assert_eq!(
                may_order_chapters(&mut std::io::Cursor::new(file)),
                expected,
                "{label}"
            );
        }
    }

    #[test]
    fn an_unread_header_counts_as_ordered() {
        let whole = matroska(&[chapters(&[])]);
        let read = |bytes: &[u8]| may_order_chapters(&mut std::io::Cursor::new(bytes));
        assert!(!read(&whole));
        assert!(read(&whole[..20]));
        let of_size = |size: u64| {
            let payload = vec![0; usize::try_from(size).unwrap()];
            matroska(&[element(&CHAPTERS_ID.to_be_bytes(), &payload)])
        };
        assert!(!read(&of_size(MAX_HEADER_BYTES)));
        assert!(read(&of_size(MAX_HEADER_BYTES + 1)));
        let void = element(&[0xEC], &[]);
        assert!(!read(&matroska(&vec![
            void.clone();
            MAX_HEADER_ELEMENTS - 1
        ])));
        assert!(read(&matroska(&vec![void; MAX_HEADER_ELEMENTS])));
    }

    #[test]
    fn a_file_is_known_by_its_content() {
        let dir = tempfile::tempdir().unwrap();
        let list = b"#EXTM3U\nhttp://127.0.0.1/x\n".to_vec();
        let disc = |start: &[u8]| {
            let mut image = vec![0; 0x8001];
            image[..start.len()].copy_from_slice(start);
            [image, b"CD001\x01".to_vec()].concat()
        };
        for (name, content, expected) in [
            ("film.mp4", list.clone(), References::Refused),
            ("film.mkv", list.clone(), References::Refused),
            ("film.zip", list.clone(), References::Refused),
            ("film.iso", list.clone(), References::Refused),
            ("film.iso", disc(&list), References::Refused),
            ("empty.mp4", Vec::new(), References::Refused),
            ("plain.mkv", matroska(&[]), References::Refused),
            (
                "ordered.mkv",
                matroska(&[chapters(&[0x45, 0xDD, 0x81, 1])]),
                References::LocalFile,
            ),
            ("disc.iso", disc(&[]), References::LocalFile),
            (
                "songs.zip",
                b"PK\x03\x04 and its names".to_vec(),
                References::LocalFile,
            ),
            ("list.m3u", list.clone(), References::LocalFile),
            ("album.CUE", b"FILE".to_vec(), References::LocalFile),
        ] {
            let path = dir.path().join(name);
            std::fs::write(&path, content).unwrap();
            assert_eq!(references_of(path.to_str().unwrap()), expected, "{name}");
            let uri = format!("file://{}", path.display());
            assert_eq!(references_of(&uri), expected, "{uri}");
        }
        let folder = dir.path().to_str().unwrap();
        assert_eq!(references_of(folder), References::LocalFile);
        let missing = dir.path().join("gone.mp4");
        assert_eq!(
            references_of(missing.to_str().unwrap()),
            References::Refused
        );
    }

    #[test]
    fn an_address_leads_on_but_an_archive_member_does_not() {
        for (target, expected) in [
            ("https://example.org/live.m3u8", References::Address),
            ("bd://", References::Address),
            ("edl://!no_clip;x", References::Address),
            ("archive:///a.zip|/film.mp4", References::Refused),
            ("ARCHIVE:///a.zip|/film.mp4", References::Refused),
            ("film.mp4", References::Refused),
        ] {
            assert_eq!(references_of(target), expected, "{target}");
        }
    }
}
