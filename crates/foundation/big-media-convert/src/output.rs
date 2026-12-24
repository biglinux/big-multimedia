//! Names of the output files, and putting them in place all or none.

use std::ffi::OsString;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use big_media_data::staging::StagedFile;
use big_media_engines::media_files::extension;

use crate::error::Result;
use crate::job::{Entry, Format, Output};
use crate::media::Identity;
use crate::process::Cancel;

/// Where the file made from `entry` is wanted; [`publish`] numbers it when the
/// name is taken.
pub(crate) fn wanted_path(
    entry: &Entry,
    output: &Output,
    made: &str,
    joined: bool,
) -> io::Result<PathBuf> {
    let folder = match &output.folder {
        Some(folder) => std::path::absolute(folder)?,
        None => entry.path.parent().unwrap_or(Path::new("/")).to_owned(),
    };
    let (stem, has_same_extension) = match &entry.track {
        Some(track) => (OsString::from(track.name.replace('/', "_")), false),
        None => (
            entry.path.file_stem().unwrap_or_default().to_owned(),
            extension(&entry.path).as_deref() == Some(made),
        ),
    };
    let mark = if joined {
        "-joined"
    } else if output.format == Format::Original {
        "-copy"
    } else if has_same_extension {
        "-converted"
    } else {
        ""
    };
    Ok(folder.join(named(stem, &format!("{mark}.{made}"))))
}

fn named(mut stem: OsString, ending: &str) -> OsString {
    stem.push(ending);
    stem
}

/// `path` with `addition` after the name, before the extension.
pub(crate) fn with_addition(path: &Path, addition: &str) -> PathBuf {
    let mut name = path.file_stem().unwrap_or_default().to_owned();
    name.push(addition);
    if let Some(extension) = path.extension() {
        name.push(".");
        name.push(extension);
    }
    path.with_file_name(name)
}

/// Give finished files their wanted names, or a numbered one where the name
/// is taken. When one cannot be placed, those already placed are removed.
pub(crate) fn publish(staged: &[(StagedFile, PathBuf)], cancel: &Cancel) -> Result<Vec<PathBuf>> {
    let mut placed = Placed(Vec::with_capacity(staged.len()));
    for (file, wanted) in staged {
        cancel.check()?;
        let path = place(file, wanted)?;
        let identity = Identity::of(&path);
        placed.0.push((path, identity?));
    }
    cancel.check()?;
    Ok(std::mem::take(&mut placed.0)
        .into_iter()
        .map(|(path, _)| path)
        .collect())
}

fn place(file: &StagedFile, wanted: &Path) -> io::Result<PathBuf> {
    let mut path = wanted.to_owned();
    for number in 1_u32.. {
        match file.publish(&path) {
            Ok(outcome) => {
                outcome.into_io_result()?;
                break;
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                path = with_addition(wanted, &format!("-{number}"));
            }
            Err(error) => return Err(error),
        }
    }
    Ok(path)
}

/// Files placed so far, removed unless all were.
struct Placed(Vec<(PathBuf, Identity)>);

impl Drop for Placed {
    fn drop(&mut self) {
        for (path, identity) in &self.0 {
            // Somebody else's file by now is not ours to remove.
            if Identity::of(path).is_ok_and(|current| current == *identity)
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
