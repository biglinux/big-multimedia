//! Names of the output files, and putting them in place all or none.

use std::ffi::{OsStr, OsString};
use std::io::{self, ErrorKind};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use big_media_data::staging::{CommitOutcome, StagedFile};
use big_media_engines::media_files::extension;

use crate::error::Result;
use crate::job::{Entry, Format, Output};
use crate::media::Identity;
use crate::process::Cancel;

/// The longest name of a file, in bytes.
const NAME_MAX: usize = 255;
/// Bytes left free in a name that is cut short.
const ADDED_LATER: usize = 32;

/// Where the file made from `entry` is wanted; [`publish`] numbers it when the
/// name is taken.
pub(crate) fn wanted_path(
    entry: &Entry,
    output: &Output,
    made: &str,
    joined: bool,
) -> io::Result<PathBuf> {
    let name = std::path::absolute(wanted_name(entry, output))?;
    let has_same_extension =
        entry.track.is_none() && extension(&entry.path).as_deref() == Some(made);
    let mark = if joined {
        "-joined"
    } else if output.format == Format::Original {
        "-copy"
    } else if has_same_extension {
        "-converted"
    } else {
        ""
    };
    let mut name = name.into_os_string();
    name.push(format!(".{made}"));
    Ok(with_addition(Path::new(&name), mark))
}

/// [`wanted_path`] without what follows the name of the source.
pub(crate) fn wanted_name(entry: &Entry, output: &Output) -> PathBuf {
    let stem = match &entry.track {
        Some(track) => OsString::from(track.name.replace('/', "_")),
        None => entry.path.file_stem().unwrap_or_default().to_owned(),
    };
    name_beside(&entry.path, output.folder.as_deref(), &stem)
}

/// The path of `name` in `folder`, or beside `source` without one.
pub(crate) fn name_beside(source: &Path, folder: Option<&Path>, name: &OsStr) -> PathBuf {
    let folder = folder.or(source.parent());
    folder.unwrap_or(Path::new("/")).join(name)
}

/// `path` with `addition` after the name, before the extension.
pub(crate) fn with_addition(path: &Path, addition: &str) -> PathBuf {
    let mut ending = OsString::from(addition);
    if let Some(extension) = path.extension() {
        ending.push(".");
        ending.push(extension);
    }
    let stem = path.file_stem().unwrap_or_default();
    path.with_file_name(with_ending(stem, &ending))
}

/// `stem` and `ending` as the name of a file.
pub(crate) fn with_ending(stem: &OsStr, ending: &OsStr) -> OsString {
    let mut name = fitting(stem, ending.len()).to_owned();
    name.push(ending);
    name
}

/// `stem`, without its end where a name cannot hold it and an ending of `bytes`.
/// Then it leaves room for a number and the like, which may come after it.
pub(crate) fn fitting(stem: &OsStr, bytes: usize) -> &OsStr {
    let stem = stem.as_bytes();
    if stem.len() + bytes <= NAME_MAX {
        return OsStr::from_bytes(stem);
    }
    let room = NAME_MAX.saturating_sub(bytes + ADDED_LATER).min(stem.len());
    // A character of UTF-8 has up to three bytes after its first one. A name in
    // another encoding is cut anywhere.
    let mut ends = (room.saturating_sub(3)..=room).rev();
    let end = ends.find(|&end| stem.get(end).is_none_or(|byte| byte & 0xC0 != 0x80));
    OsStr::from_bytes(&stem[..end.unwrap_or(room)])
}

/// Give finished files their wanted names, or a numbered one where the name
/// is taken. When one cannot be placed, those already placed are removed.
pub(crate) fn publish(staged: &[(StagedFile, PathBuf)], cancel: &Cancel) -> Result<Vec<PathBuf>> {
    let mut placed = Placed::default();
    for (file, wanted) in staged {
        placed.add(file, wanted, cancel)?;
    }
    placed.keep(cancel)
}

/// Whether a person may take out the drive that `path` is on.
fn is_removable(path: &Path) -> bool {
    let folder = path.parent().unwrap_or(path);
    let folder = folder.canonicalize().unwrap_or_else(|_| folder.to_owned());
    ["/run/media", "/media", "/mnt"]
        .iter()
        .any(|mounts| folder.starts_with(mounts))
}

/// Give `file` the name `wanted`, or a numbered one. Its source is still there,
/// so only a drive that may be taken out right after this is waited for.
fn place(file: &StagedFile, wanted: &Path) -> io::Result<PathBuf> {
    let may_be_taken_out = is_removable(wanted);
    let mut path = wanted.to_owned();
    let mut number = 0_u32;
    loop {
        let placed = if may_be_taken_out {
            match file.publish(&path) {
                Ok(CommitOutcome::PublishedNotSynced(error)) => {
                    std::fs::remove_file(&path)?;
                    return Err(error);
                }
                outcome => outcome.map(|_| ()),
            }
        } else {
            file.publish_unsynced(&path)
        };
        match placed {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                number += 1;
                path = with_addition(wanted, &format!("-{number}"));
            }
            Err(error) => return Err(error),
        }
    }
}

/// Files placed so far, removed unless [`Self::keep`] is reached.
#[derive(Default)]
pub(crate) struct Placed {
    files: Vec<(PathBuf, Option<Identity>)>,
}

impl Placed {
    /// Place `file`. Returns the name it got.
    pub(crate) fn add(
        &mut self,
        file: &StagedFile,
        wanted: &Path,
        cancel: &Cancel,
    ) -> Result<PathBuf> {
        cancel.check()?;
        let path = place(file, wanted)?;
        self.files.push((path.clone(), Identity::of(&path).ok()));
        Ok(path)
    }

    /// Every file is in place.
    pub(crate) fn keep(mut self, cancel: &Cancel) -> Result<Vec<PathBuf>> {
        cancel.check()?;
        let files = std::mem::take(&mut self.files);
        Ok(files.into_iter().map(|(path, _)| path).collect())
    }
}

impl Drop for Placed {
    fn drop(&mut self) {
        for (path, identity) in &self.files {
            // Somebody else's file by now is not ours to remove.
            if Identity::of(path).is_ok_and(|current| Some(current) == *identity)
                && let Err(error) = std::fs::remove_file(path)
            {
                log::warn!("cannot take back an output: {error}");
            }
        }
    }
}

#[cfg(test)]
#[cfg(not(miri))]
mod tests {
    use super::*;
    use crate::job::Track;

    fn staged(folder: &Path, name: &str, content: &[u8]) -> (StagedFile, PathBuf) {
        let wanted = folder.join(name);
        let file = StagedFile::new(&wanted).unwrap();
        std::fs::write(file.path(), content).unwrap();
        (file, wanted)
    }

    fn wanted(entry: &Entry, format: Format, made: &str, folder: Option<&str>) -> String {
        let output = Output {
            format,
            bitrate: None,
            bitrate_follows_channels: false,
            channels: None,
            sample_rate: None,
            allow_precision_loss: false,
            folder: folder.map(PathBuf::from),
        };
        let path = wanted_path(entry, &output, made, false).unwrap();
        path.to_str().unwrap().to_owned()
    }

    #[test]
    fn names_say_what_was_made() {
        let mut song = Entry {
            path: "/music/a.b.MP3".into(),
            track: None,
            cuts: Vec::new(),
        };
        assert_eq!(wanted(&song, Format::Flac, "flac", None), "/music/a.b.flac");
        assert_eq!(
            wanted(&song, Format::Mp3, "mp3", None),
            "/music/a.b-converted.mp3"
        );
        assert_eq!(
            wanted(&song, Format::Original, "mp3", Some("/out")),
            "/out/a.b-copy.mp3"
        );
        song.track = Some(Track {
            stream: 2,
            of: 2,
            name: "film ../ track 2".into(),
        });
        assert_eq!(
            wanted(&song, Format::Mp3, "mp3", None),
            "/music/film .._ track 2.mp3"
        );
    }

    #[test]
    fn a_linked_folder_is_known_by_its_drive() {
        let folder = tempfile::tempdir().unwrap();
        let link = folder.path().join("stick");
        std::os::unix::fs::symlink("/mnt", &link).unwrap();
        assert!(is_removable(&link.join("a.mp4")));
        assert!(is_removable(Path::new("/run/media/ana/STICK/a.mp4")));
        assert!(!is_removable(&folder.path().join("a.mp4")));
    }

    #[test]
    fn a_long_name_loses_its_end() {
        let named = |stem: &str, addition: &str| {
            let path = with_addition(Path::new(&format!("/videos/{stem}.mp4")), addition);
            path.file_name().unwrap().to_str().unwrap().to_owned()
        };
        let whole = "x".repeat(249);
        assert_eq!(named(&whole, "-1"), format!("{whole}-1.mp4"));
        // Two bytes each: 250 and the ending do not fit, nor does half of one.
        let long = format!("a{}", "é".repeat(125));
        let part = named(&long, ", part 2 of 3");
        let cut = format!("a{}", "é".repeat(102));
        assert_eq!(part, format!("{cut}, part 2 of 3.mp4"));
        let numbered = with_addition(Path::new(&part), "-12");
        assert_eq!(
            numbered.to_str(),
            Some(&*format!("{cut}, part 2 of 3-12.mp4"))
        );
        let old = OsStr::from_bytes(&[0xA0; 255]);
        assert_eq!(fitting(old, 5).len(), 218);
    }

    #[test]
    fn taken_names_are_numbered() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        std::fs::write(folder.join("song.wav"), "existing").unwrap();
        std::os::unix::fs::symlink(folder.join("missing"), folder.join("song-1.wav")).unwrap();
        let cancel = Cancel::default();
        let mut paths: Vec<PathBuf> = std::thread::scope(|scope| {
            let publishing: Vec<_> = (0..8)
                .map(|number| {
                    let file = staged(folder, "song.wav", &[number]);
                    let cancel = &cancel;
                    scope.spawn(move || publish(&[file], cancel).unwrap().remove(0))
                })
                .collect();
            publishing
                .into_iter()
                .map(|one| one.join().unwrap())
                .collect()
        });
        let mut contents: Vec<_> = paths
            .iter()
            .map(|path| std::fs::read(path).unwrap())
            .collect();
        contents.sort_unstable();
        assert_eq!(contents.concat(), [0, 1, 2, 3, 4, 5, 6, 7]);
        paths.sort_unstable();
        paths.dedup();
        assert_eq!(paths.len(), 8);
        assert_eq!(std::fs::read(folder.join("song.wav")).unwrap(), b"existing");
        assert!(!folder.join("missing").exists());
    }

    #[test]
    fn a_set_is_placed_whole_or_not_at_all() {
        let folder = tempfile::tempdir().unwrap();
        let good = staged(folder.path(), "one.wav", b"one");
        let empty = staged(folder.path(), "two.wav", b"");
        assert!(publish(&[good, empty], &Cancel::default()).is_err());
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);

        let good = staged(folder.path(), "one.wav", b"one");
        let cancel = Cancel::default();
        cancel.cancel();
        assert!(publish(&[good], &cancel).is_err());
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
    }
}
