//! Removing the sources of a job, only when nothing in them would be lost.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};

use big_media_data::i18n::i18n;

use crate::batch::Original;
use crate::job::Entry;
use crate::media::Identity;

/// What a converted entry took from its source.
pub(crate) struct Read {
    /// The source as it was when it was opened.
    pub(crate) identity: Identity,
    pub(crate) stream: u32,
    /// Audio tracks in the source.
    pub(crate) tracks: usize,
    /// The outputs hold all of the track, and the source nothing but sound.
    pub(crate) is_whole: bool,
    pub(crate) outputs: Vec<PathBuf>,
}

/// Remove each source whose every entry was converted, and all of it. `reads`
/// has one item for each of `entries`, `None` for one that failed. Tells the
/// converted ones what became of their source.
pub(crate) fn remove_originals(
    entries: &[Entry],
    reads: &[Option<Read>],
    permanently: bool,
    remove: &dyn Fn(&Path) -> io::Result<()>,
) -> Vec<Option<Original>> {
    // One file can be in the queue through a link as well.
    let mut sources = BTreeMap::<PathBuf, Vec<usize>>::new();
    for (index, entry) in entries.iter().enumerate() {
        let path = entry.path.canonicalize();
        sources
            .entry(path.unwrap_or_else(|_| entry.path.clone()))
            .or_default()
            .push(index);
    }
    let mut originals = vec![None; entries.len()];
    for (path, indexes) in &sources {
        let paths = indexes
            .iter()
            .filter_map(|&index| Some(&entries.get(index)?.path));
        let kept = reason_to_keep(
            path,
            paths,
            indexes.iter().filter_map(|&index| reads.get(index)),
        )
        .or_else(|| {
            let error = remove(path).err()?;
            log::warn!("original kept: {error}");
            Some(if permanently {
                i18n("The original could not be deleted and was kept.")
            } else {
                i18n("The original could not be moved to the Trash and was kept.")
            })
        });
        let original = Original {
            is_kept: kept.is_some(),
            message: kept.unwrap_or_else(|| {
                if permanently {
                    i18n("The original was deleted.")
                } else {
                    i18n("The original was moved to the Trash.")
                }
            }),
        };
        for &index in indexes {
            if matches!(reads.get(index), Some(Some(_))) {
                originals[index] = Some(original.clone());
            }
        }
    }
    originals
}

/// Why the source at `path`, in the queue as `paths`, has to stay.
fn reason_to_keep<'a>(
    path: &Path,
    mut paths: impl Iterator<Item = &'a PathBuf>,
    reads: impl Iterator<Item = &'a Option<Read>>,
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
    if reads.iter().any(|read| !read.is_whole) {
        return Some(i18n(
            "The converted file holds only part of the original, so the original was kept.",
        ));
    }
    if paths.any(|path| path.is_symlink()) {
        return Some(i18n(
            "The original is a link and was kept; its target is not moved.",
        ));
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
        return Some(i18n(
            "The converted file could not be verified, so the original was kept.",
        ));
    }
    None
}

#[cfg(test)]
#[cfg(not(miri))]
mod tests {
    use super::*;
    use crate::job::Track;
    use std::cell::RefCell;

    struct Case {
        folder: tempfile::TempDir,
        entries: Vec<Entry>,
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
            let entry = |stream| Entry {
                path: source.clone(),
                track: (tracks > 1).then(|| Track {
                    stream,
                    of: tracks as usize,
                    name: "track".into(),
                }),
                cuts: Vec::new(),
            };
            let read = |stream| {
                Some(Read {
                    identity: Identity::of(&source).unwrap(),
                    stream,
                    tracks: tracks as usize,
                    is_whole: true,
                    outputs: vec![output.clone()],
                })
            };
            Self {
                entries: (0..tracks).map(entry).collect(),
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
        case.first().is_whole = false;
        case.assert_kept("only part");
    }

    #[test]
    fn a_link_and_its_target_are_kept() {
        let mut case = Case::new(1);
        let link = case.folder.path().join("link.mka");
        std::os::unix::fs::symlink(&case.entries[0].path, &link).unwrap();
        case.entries[0].path = link;
        case.assert_kept("is a link");
    }

    #[test]
    fn a_failure_through_a_linked_folder_keeps_the_source() {
        let mut case = Case::new(1);
        let linked = case.folder.path().join("linked");
        std::os::unix::fs::symlink(case.folder.path(), &linked).unwrap();
        let mut same = case.entries[0].clone();
        same.path = linked.join("source.mka");
        case.entries.push(same);
        case.reads.push(None);
        case.assert_kept("was not converted");
    }

    #[test]
    fn a_source_changed_since_is_kept() {
        let case = Case::new(1);
        std::fs::write(&case.entries[0].path, "another sound").unwrap();
        case.assert_kept("changed after");
        std::fs::remove_file(&case.entries[0].path).unwrap();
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
        let source = case.entries[0].path.clone();
        let same = case.folder.path().join("same.mka");
        std::fs::hard_link(&source, &same).unwrap();
        case.first().outputs = vec![same];
        case.assert_kept("could not be verified");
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
