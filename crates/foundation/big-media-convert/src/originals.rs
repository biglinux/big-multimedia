//! Removing the sources of a job, only when nothing in them would be lost.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};

use big_media_data::i18n::i18n;
use big_media_data::staging::sync;

use crate::batch::Original;
use crate::media::Identity;

/// What a converted entry took from its source.
pub(crate) struct Read {
    /// The source as it was when it was opened.
    pub(crate) identity: Identity,
    pub(crate) stream: u32,
    /// Audio tracks in the source.
    pub(crate) tracks: usize,
    /// What the outputs do not have of the source, as a reason to keep it.
    pub(crate) loss: Option<String>,
    pub(crate) outputs: Vec<PathBuf>,
}

/// Remove each source whose every entry was converted, and all of it. `reads`
/// has one item for each of `entries`, the paths they were read from, and
/// `None` for one that failed. Tells the converted ones what became of their
/// source.
pub(crate) fn remove_originals(
    entries: &[impl AsRef<Path>],
    reads: &[Option<Read>],
    permanently: bool,
    remove: &dyn Fn(&Path) -> io::Result<()>,
) -> Vec<Option<Original>> {
    remove_synchronized(entries, reads, permanently, remove, &sync)
}

/// [`remove_originals`], where `sync` makes an output outlive a power cut.
fn remove_synchronized(
    entries: &[impl AsRef<Path>],
    reads: &[Option<Read>],
    permanently: bool,
    remove: &dyn Fn(&Path) -> io::Result<()>,
    sync: &dyn Fn(&Path) -> io::Result<()>,
) -> Vec<Option<Original>> {
    // The kernel tells a write that failed only once, and one output can have
    // several sources.
    let mut known = BTreeMap::<PathBuf, bool>::new();
    let mut is_synchronized = |output: &Path| {
        *known.entry(output.to_owned()).or_insert_with(|| {
            sync(output)
                .inspect_err(|error| log::warn!("an output was not synchronized: {error}"))
                .is_ok()
        })
    };
    let mut originals = vec![None; entries.len()];
    for (path, indexes) in &sources(entries) {
        let paths = indexes
            .iter()
            .filter_map(|&index| Some(entries.get(index)?.as_ref()));
        let of_source = indexes.iter().filter_map(|&index| reads.get(index));
        let reason = reason_to_keep(path, paths, of_source, &mut is_synchronized);
        let original = remove_original(path, reason, permanently, remove);
        for &index in indexes {
            if matches!(reads.get(index), Some(Some(_))) {
                originals[index] = Some(original.clone());
            }
        }
    }
    originals
}

/// Each source, and the places of the `entries` made from it. One file can be
/// in the queue through a link as well.
fn sources(entries: &[impl AsRef<Path>]) -> BTreeMap<PathBuf, Vec<usize>> {
    let mut sources = BTreeMap::<PathBuf, Vec<usize>>::new();
    for (index, path) in entries.iter().map(AsRef::as_ref).enumerate() {
        sources
            .entry(path.canonicalize().unwrap_or_else(|_| path.to_owned()))
            .or_default()
            .push(index);
    }
    sources
}

/// Remove the source at `path`, unless there is a `reason` to keep it.
fn remove_original(
    path: &Path,
    reason: Option<String>,
    permanently: bool,
    remove: &dyn Fn(&Path) -> io::Result<()>,
) -> Original {
    let kept = reason.or_else(|| {
        let error = remove(path).err()?;
        log::warn!("original kept: {error}");
        Some(if permanently {
            i18n("The original could not be deleted and was kept.")
        } else {
            i18n("The original could not be moved to the Trash and was kept.")
        })
    });
    Original {
        is_kept: kept.is_some(),
        message: kept.unwrap_or_else(|| {
            if permanently {
                i18n("The original was deleted.")
            } else {
                i18n("The original was moved to the Trash.")
            }
        }),
    }
}

/// Why the source at `path`, in the queue as `paths`, has to stay.
fn reason_to_keep<'a>(
    path: &Path,
    mut paths: impl Iterator<Item = &'a Path>,
    reads: impl Iterator<Item = &'a Option<Read>>,
    is_synchronized: &mut dyn FnMut(&Path) -> bool,
) -> Option<String> {
    let Some(reads) = reads.map(Option::as_ref).collect::<Option<Vec<_>>>() else {
        return Some(i18n(
            "Another entry made from this original was not converted, so the original was kept.",
        ));
    };
    let converted: BTreeSet<u32> = reads.iter().map(|read| read.stream).collect();
    if reads.iter().any(|read| converted.len() < read.tracks) {
        return Some(i18n(
            "Not every audio track of this video was converted in this run, so the original was kept.",
        ));
    }
    if let Some(loss) = reads.iter().find_map(|read| read.loss.clone()) {
        return Some(loss);
    }
    if paths.any(Path::is_symlink) {
        return Some(i18n(
            "The original is a link and was kept; its target is not moved.",
        ));
    }
    let unverified = || i18n("The converted file could not be verified, so the original was kept.");
    // From here on the outputs are all there is of it, even after a power cut.
    let mut outputs = reads.iter().flat_map(|read| &read.outputs);
    if !outputs.all(|output| is_synchronized(output)) {
        return Some(unverified());
    }
    let Some(current) = Identity::of(path)
        .ok()
        .filter(|current| reads.iter().all(|read| read.identity == *current))
    else {
        return Some(i18n(
            "The original changed after it was converted and was kept.",
        ));
    };
    let is_sound = |read: &&Read| {
        let holds = |output: &PathBuf| {
            Identity::of(output)
                .is_ok_and(|output| output.has_content() && !output.is_file(current))
        };
        !read.outputs.is_empty() && read.outputs.iter().all(holds)
    };
    if !reads.iter().all(is_sound) {
        return Some(unverified());
    }
    None
}

#[cfg(test)]
#[cfg(not(miri))]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    struct Case {
        folder: tempfile::TempDir,
        entries: Vec<PathBuf>,
        reads: Vec<Option<Read>>,
    }

    impl Case {
        /// `tracks` entries of one source, each converted whole.
        fn new(tracks: u32) -> Self {
            let folder = tempfile::tempdir().unwrap();
            let source = folder.path().join("source.mka");
            let output = folder.path().join("output.flac");
            std::fs::write(&source, "sound").unwrap();
            std::fs::write(&output, "converted").unwrap();
            let read = |stream| {
                Some(Read {
                    identity: Identity::of(&source).unwrap(),
                    stream,
                    tracks: tracks as usize,
                    loss: None,
                    outputs: vec![output.clone()],
                })
            };
            Self {
                entries: vec![source.clone(); tracks as usize],
                reads: (0..tracks).map(read).collect(),
                folder,
            }
        }

        fn first(&mut self) -> &mut Read {
            self.reads[0].as_mut().unwrap()
        }

        /// The paths removed, and what the first converted entry is told.
        fn run(&self) -> (usize, String) {
            let removed = RefCell::new(Vec::new());
            let originals = remove_originals(&self.entries, &self.reads, false, &|path| {
                removed.borrow_mut().push(path.to_owned());
                Ok(())
            });
            for (original, read) in originals.iter().zip(&self.reads) {
                assert_eq!(original.is_some(), read.is_some());
            }
            let told = originals.into_iter().flatten().next().unwrap();
            let removed = removed.into_inner().len();
            assert_eq!(told.is_kept, removed == 0);
            (removed, told.message)
        }

        fn assert_kept(&self, because: &str) {
            let (removed, message) = self.run();
            assert_eq!(removed, 0);
            assert!(message.contains(because), "{message}");
        }
    }

    #[test]
    fn a_source_converted_whole_is_removed_once() {
        assert_eq!(Case::new(1).run().0, 1);
        assert_eq!(Case::new(2).run().0, 1);
    }

    #[test]
    fn a_failed_entry_keeps_the_source() {
        let mut case = Case::new(2);
        case.reads[1] = None;
        case.assert_kept("was not converted");
    }

    #[test]
    fn a_track_left_out_keeps_the_source() {
        let mut case = Case::new(2);
        case.entries.pop();
        case.reads.pop();
        case.assert_kept("Not every audio track");
        // The same track twice is still one track.
        let mut case = Case::new(2);
        case.first().stream = 1;
        case.assert_kept("Not every audio track");
    }

    #[test]
    fn a_part_keeps_the_source() {
        let mut case = Case::new(2);
        case.first().loss = Some("only part".into());
        case.assert_kept("only part");
    }

    #[test]
    fn a_link_and_its_target_are_kept() {
        let mut case = Case::new(1);
        let link = case.folder.path().join("link.mka");
        std::os::unix::fs::symlink(&case.entries[0], &link).unwrap();
        case.entries[0] = link;
        case.assert_kept("is a link");
    }

    #[test]
    fn a_failure_through_a_linked_folder_keeps_the_source() {
        let mut case = Case::new(1);
        let linked = case.folder.path().join("linked");
        std::os::unix::fs::symlink(case.folder.path(), &linked).unwrap();
        case.entries.push(linked.join("source.mka"));
        case.reads.push(None);
        case.assert_kept("was not converted");
    }

    #[test]
    fn a_source_changed_since_is_kept() {
        let case = Case::new(1);
        std::fs::write(&case.entries[0], "another sound").unwrap();
        case.assert_kept("changed after");
        std::fs::remove_file(&case.entries[0]).unwrap();
        case.assert_kept("changed after");
    }

    #[test]
    fn a_source_without_a_sound_output_is_kept() {
        let mut case = Case::new(2);
        case.first().outputs.clear();
        case.assert_kept("could not be verified");

        let case = Case::new(1);
        std::fs::write(case.folder.path().join("output.flac"), "").unwrap();
        case.assert_kept("could not be verified");
        std::fs::remove_file(case.folder.path().join("output.flac")).unwrap();
        case.assert_kept("could not be verified");

        let mut case = Case::new(1);
        let source = case.entries[0].clone();
        let same = case.folder.path().join("same.mka");
        std::fs::hard_link(&source, &same).unwrap();
        case.first().outputs = vec![same];
        case.assert_kept("could not be verified");
    }

    #[test]
    fn a_failed_write_keeps_every_joined_source() {
        let mut case = Case::new(1);
        let second = case.folder.path().join("second.mka");
        std::fs::write(&second, "more sound").unwrap();
        let outputs = case.first().outputs.clone();
        case.reads.push(Some(Read {
            identity: Identity::of(&second).unwrap(),
            stream: 0,
            tracks: 1,
            loss: None,
            outputs,
        }));
        case.entries.push(second);
        let has_failed = Cell::new(false);
        let sync = |_: &Path| {
            if has_failed.replace(true) {
                Ok(())
            } else {
                Err(io::Error::other("write failed"))
            }
        };
        let refuse = |path: &Path| panic!("{} was removed", path.display());
        let originals = remove_synchronized(&case.entries, &case.reads, true, &refuse, &sync);
        assert!(originals.iter().flatten().all(|original| original.is_kept));
        assert_eq!(originals.iter().flatten().count(), 2);
    }

    #[test]
    fn a_refused_removal_is_told() {
        let case = Case::new(1);
        let refuse = |_: &Path| Err(io::Error::other("no Trash on this device"));
        for (permanently, words) in [(false, "to the Trash and was kept"), (true, "be deleted")] {
            let originals = remove_originals(&case.entries, &case.reads, permanently, &refuse);
            let original = originals[0].as_ref().unwrap();
            assert!(original.is_kept && original.message.contains(words));
        }
    }
}
