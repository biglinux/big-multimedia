//! Copying finished files to a drive that may be pulled out right after.

use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use big_media_data::i18n::i18n;
use big_media_data::staging::{StagedFile, sync_parent};
use big_os_kit::mount_table::{mount_of, mountinfo};

use crate::error::{Error, Result};
use crate::output::publish;
use crate::process::Cancel;

/// Bytes written between two looks at the [`Cancel`], each on the drive before
/// the next: what is told of a slow one is then what it holds.
const STEP: u64 = 8 << 20;

/// Copy `files` into `folder`, all or none, each under its own name or a
/// numbered one where that is taken. `report` gets the fraction that is on the
/// drive. Returns the copies.
///
/// # Errors
///
/// [`Error::Cancelled`], or that a file could not be read or written.
pub fn copy_files(
    files: &[PathBuf],
    folder: &Path,
    cancel: &Cancel,
    report: &dyn Fn(f64),
) -> Result<Vec<PathBuf>> {
    let mut opened = Vec::with_capacity(files.len());
    for path in files {
        let of_file = |error| Error::reading(path, error);
        let file = File::open(path).map_err(of_file)?;
        opened.push((path, file.metadata().map_err(of_file)?.len(), file));
    }
    let table = mountinfo();
    let filesystem = mount_of(&table, folder).map_or_default(|mount| mount.filesystem);
    if (opened.iter()).any(|(_, size, _)| !may_hold(filesystem, *size)) {
        return Err(Error::new(i18n(
            "This drive takes files of up to 4 GB, because it is formatted as FAT32. Save the video with a size limit under that, or use another drive.",
        )));
    }
    let all: u64 = opened.iter().map(|(_, size, _)| size).sum();
    let mut done = 0;
    let mut staged = Vec::with_capacity(files.len());
    for (path, _, mut file) in opened {
        let wanted = folder.join(path.file_name().unwrap_or_default());
        let stage = StagedFile::new(&wanted)?;
        let mut copy = OpenOptions::new().write(true).open(stage.path())?;
        loop {
            cancel.check()?;
            let copied = io::copy(&mut Read::by_ref(&mut file).take(STEP), &mut copy)?;
            if copied == 0 {
                break;
            }
            copy.sync_data()?;
            done += copied;
            report(done as f64 / all.max(done) as f64);
        }
        copy.sync_all()?;
        staged.push((stage, wanted));
    }
    let copies = publish(&staged, cancel)?;
    // The drive may be taken out as soon as this is over.
    if let Some(Err(error)) = copies.last().map(|copy| sync_parent(copy)) {
        log::warn!("the folder of the copies was not synchronized: {error}");
    }
    Ok(copies)
}

/// Whether a file of `size` bytes can be on a drive of type `filesystem`.
fn may_hold(filesystem: &str, size: u64) -> bool {
    !matches!(filesystem, "vfat" | "msdos") || u32::try_from(size).is_ok()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::fs;

    use super::*;

    fn names(folder: &Path) -> Vec<String> {
        let files = fs::read_dir(folder).expect("the folder");
        let mut names: Vec<_> = files
            .map(|file| {
                file.expect("a file")
                    .file_name()
                    .into_string()
                    .expect("text")
            })
            .collect();
        names.sort_unstable();
        names
    }

    #[test]
    fn copies_take_free_names() {
        let [from, drive] = [(); 2].map(|()| tempfile::tempdir().expect("a folder"));
        let files = ["film.mp4", "film.srt"].map(|name| from.path().join(name));
        let long = vec![7; STEP as usize + 5];
        fs::write(&files[0], &long).expect("a file");
        fs::write(&files[1], "text").expect("a file");
        fs::write(drive.path().join("film.mp4"), "older").expect("a file");
        let told = RefCell::<Vec<f64>>::default();
        let report = |fraction| told.borrow_mut().push(fraction);
        let copies = copy_files(&files, drive.path(), &Cancel::default(), &report);
        let copies = copies.expect("copies");
        assert_eq!(names(drive.path()), ["film-1.mp4", "film.mp4", "film.srt"]);
        assert_eq!(fs::read(&copies[0]).expect("the copy"), long);
        assert_eq!(fs::read(&copies[1]).expect("the copy"), b"text");
        let older = fs::read(drive.path().join("film.mp4"));
        assert_eq!(older.expect("the older"), b"older");
        let told = told.into_inner();
        assert!(told.is_sorted() && told.len() == 3, "{told:?}");
        assert_eq!(told.last(), Some(&1.0));
    }

    #[test]
    fn a_stopped_copy_leaves_nothing() {
        let [from, drive] = [(); 2].map(|()| tempfile::tempdir().expect("a folder"));
        let files = ["one.mp4", "two.mp4"].map(|name| from.path().join(name));
        for file in &files {
            fs::write(file, "video").expect("a file");
        }
        let cancel = Cancel::default();
        let stopped = copy_files(&files, drive.path(), &cancel, &|_| cancel.cancel());
        assert_eq!(stopped, Err(Error::Cancelled));
        fs::remove_file(&files[1]).expect("a file");
        let gone = copy_files(&files, drive.path(), &Cancel::default(), &|_| {});
        assert!(gone.is_err_and(|error| error.to_string().contains("two.mp4")));
        assert_eq!(names(drive.path()), Vec::<String>::new());
    }

    #[test]
    fn an_old_format_takes_no_large_file() {
        let limit = u64::from(u32::MAX);
        assert!(may_hold("vfat", limit));
        assert!(!may_hold("vfat", limit + 1));
        assert!(may_hold("exfat", limit + 1));
    }
}
