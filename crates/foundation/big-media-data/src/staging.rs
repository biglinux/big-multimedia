// SPDX-License-Identifier: MIT
//! Files written next to the person's own files (downloads, screenshots,
//! playlists, retagged songs): staged under a hidden name, then published
//! without replacing anything, and swept when the process that staged them
//! died. Program state goes through `big_os_kit::storage` instead.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};

use rustix::io::Errno;

/// Result after atomic publication; an error before publication remains Err.
#[derive(Debug)]
pub enum CommitOutcome {
    /// Contents and the containing directory were synchronized.
    Durable,
    /// The destination holds the new bytes, but the directory fsync failed.
    PublishedNotSynced(io::Error),
}

impl CommitOutcome {
    /// Collapse into `io::Result`; the error says publication occurred.
    /// Transactional callers match the outcome instead of retrying.
    ///
    /// # Errors
    ///
    /// [`Self::PublishedNotSynced`]'s error, saying the file was published.
    pub fn into_io_result(self) -> io::Result<()> {
        match self {
            Self::Durable => Ok(()),
            Self::PublishedNotSynced(error) => Err(io::Error::other(format!(
                "new contents published, durability not confirmed: {error}"
            ))),
        }
    }
}

/// Wait until the file at `path` and its name would outlive a power cut.
///
/// # Errors
///
/// The open or `fsync` failure of the file or of its directory.
pub fn sync(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()?;
    sync_parent(path)
}

/// Synchronize the containing directory after publication (no rewrite).
///
/// # Errors
///
/// The open or `fsync` failure of the directory.
pub fn sync_parent(path: &Path) -> io::Result<()> {
    File::open(parent(path))?.sync_all()
}

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

/// Leading name of every staging entry next to user files.
const STAGING_PREFIX: &str = ".big-media-";

/// Whether `name` is a write in progress of this module, which a media
/// scanner must not import.
#[must_use]
pub fn is_staging_name(name: &std::ffi::OsStr) -> bool {
    name.as_encoded_bytes()
        .starts_with(STAGING_PREFIX.as_bytes())
}

/// Name prefix, carrying this machine's tag and this process's PID, for
/// staging next to user files; [`remove_stale_staging`] removes such entries
/// once the process has exited.
#[must_use]
pub fn staging_prefix() -> String {
    format!(
        "{STAGING_PREFIX}{}-{}-",
        machine_tag().unwrap_or("unknown"),
        std::process::id()
    )
}

/// `m` and the first 8 hex digits of `/etc/machine-id`: a folder shared by
/// two machines holds staging whose PID means nothing to the other one's
/// process table. `None` when the id cannot be read; such staging is never
/// removed.
fn machine_tag() -> Option<&'static str> {
    static TAG: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    TAG.get_or_init(|| {
        let id = big_os_kit::file_io::read_bounded_if_exists(Path::new("/etc/machine-id"), 64)
            .ok()??;
        let hex = id.get(..8)?;
        hex.iter()
            .all(u8::is_ascii_hexdigit)
            .then(|| format!("m{}", String::from_utf8_lossy(hex).to_ascii_lowercase()))
    })
    .as_deref()
}

/// Best-effort removal of the staging entries in `directory` that a killed
/// process of the current user on this machine left behind, once per
/// directory per process: callers stage many files into one folder. A live
/// owner keeps its entries.
pub fn remove_stale_staging(directory: &Path) {
    use std::os::unix::fs::MetadataExt;
    static SWEPT: std::sync::Mutex<std::collections::BTreeSet<PathBuf>> =
        std::sync::Mutex::new(std::collections::BTreeSet::new());
    let Some(tag) = machine_tag() else {
        return;
    };
    if !SWEPT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(directory.to_owned())
    {
        return;
    }
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let uid = rustix::process::geteuid().as_raw();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(|name| staging_owner(name, tag)) else {
            continue;
        };
        // Signal 0 only asks whether the process exists; another user's
        // process answers EPERM and keeps its entries.
        if rustix::process::test_kill_process(pid) != Err(Errno::SRCH) {
            continue;
        }
        // DirEntry::metadata does not follow symlinks.
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if metadata.uid() != uid {
            continue;
        }
        let path = entry.path();
        if metadata.is_dir() {
            remove_directory_nofollow(rustix::fs::CWD, &path, uid, metadata.dev());
        } else {
            let _ = fs::remove_file(&path);
        }
    }
}

/// Remove the folder `name` of `parent` with all in it, as far as `uid` owns the
/// folders and they are on `device`. Each is reached through the descriptor of the
/// one it is in, opened without following a symlink: a name swapped for a link
/// after it was checked never leads the removal into another folder.
fn remove_directory_nofollow(
    parent: impl AsFd,
    name: impl rustix::path::Arg + Copy,
    uid: u32,
    device: u64,
) {
    use rustix::fs::{AtFlags, Mode, OFlags};
    let Ok(directory) = rustix::fs::openat(
        &parent,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) else {
        return;
    };
    if !rustix::fs::fstat(&directory).is_ok_and(|stat| stat.st_uid == uid && stat.st_dev == device)
    {
        return;
    }
    let Ok(staged) = rustix::fs::Dir::read_from(&directory) else {
        return;
    };
    for entry in staged.flatten() {
        let name = entry.file_name();
        if name != c"."
            && name != c".."
            && rustix::fs::unlinkat(&directory, name, AtFlags::empty()).is_err()
        {
            remove_directory_nofollow(&directory, name, uid, device);
        }
    }
    let _ = rustix::fs::unlinkat(&parent, name, AtFlags::REMOVEDIR);
}

/// The PID in a staging name made on the machine tagged `tag`.
fn staging_owner(name: &str, tag: &str) -> Option<rustix::process::Pid> {
    let rest = name.strip_prefix(STAGING_PREFIX)?.strip_prefix(tag)?;
    let (pid, _) = rest.strip_prefix('-')?.split_once('-')?;
    rustix::process::Pid::from_raw(pid.parse().ok()?)
}

/// Private staging file in the destination filesystem. Dropping it removes only
/// its private directory, never the final output. Keep it owned until the writer
/// has exited, not merely until cancellation was requested.
#[derive(Debug)]
pub struct StagedFile {
    directory: PathBuf,
    path: PathBuf,
}

impl StagedFile {
    /// Reserve a mode-0700 directory holding a regular file created with the
    /// umask's mode, which the published file keeps. The extension is inherited
    /// so tools that infer an encoder/container see the intended type.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a target without a file name, the random source's
    /// failure, or the creation of the directory or the file.
    pub fn new(target: &Path) -> io::Result<Self> {
        let name = target
            .file_name()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing target name"))?;
        let parent = parent(target);
        remove_stale_staging(parent);
        let hex = big_os_kit::random::random_hex_id()?;
        let directory = parent.join(format!("{}{hex}", staging_prefix()));
        let mut builder = fs::DirBuilder::new();
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&directory)?;
        let stage = Self {
            path: directory.join(name),
            directory,
        };
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&stage.path)?;
        Ok(stage)
    }

    /// Path for the external writer. Do not expose it as a final user result.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Publish without replacing an existing destination, which fails with
    /// `AlreadyExists`. Atomic unless the filesystem supports neither hard links
    /// nor `RENAME_NOREPLACE`, where the bytes are copied into a newly created
    /// file. Validate the media first. The outcome says whether it is durable.
    /// An empty file is refused as a failed writer's output.
    ///
    /// # Errors
    ///
    /// `AlreadyExists`, `InvalidData` for an empty output, or the failure
    /// to read, sync or place the staged file.
    pub fn publish(&self, target: &Path) -> io::Result<CommitOutcome> {
        self.place(target, false)
    }

    /// [`Self::publish`] without waiting for the drive, for what can be made
    /// again: a power cut may still take the file. [`sync`] ends that.
    ///
    /// # Errors
    ///
    /// As [`Self::publish`], without the synchronization.
    pub fn publish_unsynced(&self, target: &Path) -> io::Result<()> {
        self.open(false)?;
        self.name(target)
    }

    /// [`Self::publish`] for a copy of a file that exists elsewhere, such as a
    /// move across filesystems, where an empty file is a complete copy.
    ///
    /// # Errors
    ///
    /// As [`Self::publish`], without the refusal of an empty file.
    pub fn publish_copy(&self, target: &Path) -> io::Result<CommitOutcome> {
        self.place(target, true)
    }

    fn place(&self, target: &Path, empty_allowed: bool) -> io::Result<CommitOutcome> {
        self.open(empty_allowed)?.sync_all()?;
        self.name(target)?;
        Ok(match sync_parent(target) {
            Ok(()) => CommitOutcome::Durable,
            Err(error) => CommitOutcome::PublishedNotSynced(error),
        })
    }

    fn open(&self, empty_allowed: bool) -> io::Result<File> {
        let file = big_os_kit::file_io::open_regular_no_follow(&self.path)?;
        if file.metadata()?.len() == 0 && !empty_allowed {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "output is empty",
            ));
        }
        Ok(file)
    }

    fn name(&self, target: &Path) -> io::Result<()> {
        place_no_replace(
            &self.path,
            target,
            hard_link,
            big_os_kit::file_io::rename_no_replace,
        )
    }
}

fn hard_link(stage: &Path, target: &Path) -> io::Result<()> {
    fs::hard_link(stage, target)
}

/// Whether `error` is a filesystem refusing a hard link (FAT, exFAT, some
/// FUSE and SMB mounts) rather than a failure of this one.
fn link_refused(error: &io::Error) -> bool {
    [
        Errno::PERM,
        Errno::OPNOTSUPP,
        Errno::XDEV,
        Errno::MLINK,
        Errno::NOSYS,
    ]
    .iter()
    .any(|refusal| error.raw_os_error() == Some(refusal.raw_os_error()))
}

type MoveStep = fn(&Path, &Path) -> io::Result<()>;

/// Move `stage` to the absent `target`: a hard link, then a no-replace rename
/// where links are refused, then an exclusive create and copy where that
/// rename is unsupported too. `rename` falls back to a link itself where the
/// flag is unsupported, so its link refusal also means unsupported.
fn place_no_replace(
    stage: &Path,
    target: &Path,
    link: MoveStep,
    rename: MoveStep,
) -> io::Result<()> {
    match link(stage, target) {
        Ok(()) => return Ok(()),
        Err(error) if !link_refused(&error) => return Err(error),
        Err(_) => {}
    }
    match rename(stage, target) {
        Err(error)
            if error.raw_os_error() == Some(Errno::INVAL.raw_os_error())
                || link_refused(&error) => {}
        result => return result,
    }
    let mut input = File::open(stage)?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)?;
    let copied = io::copy(&mut input, &mut output).and_then(|_| output.sync_all());
    if copied.is_err() {
        // create_new made this file, so it holds only our partial copy.
        let _ = fs::remove_file(target);
    }
    copied
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        // Nonrecursive: never traverse a directory planted by another process.
        let _ = fs::remove_dir(&self.directory);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    fn directory() -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "big-staging-test-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        path
    }
    #[test]
    fn staging_names_recognized() {
        for (name, staging) in [
            (".big-media-1-2.tmp", true),
            ("song.mp3", false),
            (".big-other", false),
        ] {
            assert_eq!(
                is_staging_name(std::ffi::OsStr::new(name)),
                staging,
                "{name}"
            );
        }
    }
    #[test]
    fn staging_never_replaces_existing_output() {
        let dir = directory();
        let target = dir.join("out.png");
        fs::write(&target, b"original").unwrap();
        let stage = StagedFile::new(&target).unwrap();
        fs::write(stage.path(), b"new").unwrap();
        assert!(stage.publish(&target).is_err());
        drop(stage);
        assert_eq!(fs::read(&target).unwrap(), b"original");
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn only_copies_publish_empty_files() {
        let dir = directory();
        let target = dir.join("out.png");
        let stage = StagedFile::new(&target).unwrap();
        let error = stage.publish(&target).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(!target.exists());
        stage
            .publish_copy(&target)
            .unwrap()
            .into_io_result()
            .unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"");
        drop(stage);
        fs::remove_dir_all(dir).unwrap();
    }
    /// Staging of an exited process of this machine is removed by the next
    /// staging in that directory; a live process keeps its own, and another
    /// machine's is never judged by this process table. No PID reaches `i32::MAX`.
    #[test]
    fn staging_removes_dead_process_leftovers() {
        let dir = directory();
        let tag = machine_tag().expect("this machine has an id");
        let dead_directory = dir.join(format!(".big-media-{tag}-{}-0a1b", i32::MAX));
        fs::create_dir(&dead_directory).unwrap();
        fs::write(dead_directory.join("out.png"), b"partial").unwrap();
        // As a cut leaves one for each part.
        let part = dead_directory.join("shot-0");
        fs::create_dir_all(part.join("deeper")).unwrap();
        fs::write(part.join("deeper/picture.mp4"), b"partial").unwrap();
        let kept = dir.join("kept");
        fs::create_dir(&kept).unwrap();
        fs::write(kept.join("film.mp4"), b"film").unwrap();
        std::os::unix::fs::symlink(&kept, part.join("folder")).unwrap();
        std::os::unix::fs::symlink(kept.join("film.mp4"), part.join("file")).unwrap();
        let dead_link = dir.join(format!(".big-media-{tag}-{}-1c2d", i32::MAX));
        std::os::unix::fs::symlink(&kept, &dead_link).unwrap();
        let dead_file = dir.join(format!(".big-media-{tag}-{}-x7Yz.flac", i32::MAX));
        fs::write(&dead_file, b"partial").unwrap();
        let live_directory = dir.join(format!("{}0a1b", staging_prefix()));
        fs::create_dir(&live_directory).unwrap();
        let other_machine = dir.join(format!(".big-media-m00000000-{}-0a1b", i32::MAX));
        fs::create_dir(&other_machine).unwrap();
        let stage = StagedFile::new(&dir.join("out.png")).unwrap();
        assert!(!dead_directory.exists());
        assert!(!dead_file.exists());
        assert!(!dead_link.is_symlink());
        assert_eq!(fs::read(kept.join("film.mp4")).unwrap(), b"film");
        assert!(live_directory.exists());
        assert!(other_machine.exists());
        assert!(stage.path().exists());
        drop(stage);
        fs::remove_dir_all(dir).unwrap();
    }
    /// A published file is as readable as any file the user creates, so media
    /// servers and other accounts can read downloads and exports.
    #[test]
    fn published_file_follows_umask() {
        use std::os::unix::fs::PermissionsExt;
        let dir = directory();
        let reference = dir.join("reference");
        File::create(&reference).unwrap();
        let target = dir.join("out.png");
        let stage = StagedFile::new(&target).unwrap();
        fs::write(stage.path(), b"new").unwrap();
        stage.publish(&target).unwrap().into_io_result().unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&target), mode(&reference));
        fs::remove_dir_all(dir).unwrap();
    }
    fn refuse_link(_: &Path, _: &Path) -> io::Result<()> {
        Err(Errno::PERM.into())
    }
    fn rename_unsupported(_: &Path, _: &Path) -> io::Result<()> {
        Err(Errno::INVAL.into())
    }
    /// `big_os_kit::file_io::rename_no_replace` where the flag is unsupported
    /// and its own link fallback is refused too.
    fn rename_link_refused(_: &Path, _: &Path) -> io::Result<()> {
        Err(Errno::PERM.into())
    }
    #[test]
    fn unreadable_stage_leaves_no_target() {
        let dir = directory();
        let target = dir.join("out.png");
        let missing = dir.join("stage");
        place_no_replace(&missing, &target, refuse_link, rename_unsupported).unwrap_err();
        assert!(!target.exists());
        fs::remove_dir_all(dir).unwrap();
    }
    /// Guards: recovery: a copy that fails after creating the target takes it
    /// away again. A folder opens like a file and refuses the first read.
    #[test]
    fn failed_copy_removes_partial_target() {
        let dir = directory();
        let target = dir.join("out.png");
        let stage = dir.join("stage");
        fs::create_dir(&stage).unwrap();
        let error = place_no_replace(&stage, &target, refuse_link, rename_unsupported).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::IsADirectory);
        assert!(!target.exists());
        fs::remove_dir_all(dir).unwrap();
    }
    /// Filesystems without hard links (FAT, exFAT, some FUSE and SMB mounts)
    /// fall back to a no-replace rename, then to an exclusive create and copy.
    #[test]
    fn publish_falls_back_without_replacing() {
        let steps: [(MoveStep, MoveStep); 4] = [
            (hard_link, big_os_kit::file_io::rename_no_replace),
            (refuse_link, big_os_kit::file_io::rename_no_replace),
            (refuse_link, rename_unsupported),
            (refuse_link, rename_link_refused),
        ];
        for (index, (link, rename)) in steps.into_iter().enumerate() {
            let dir = directory();
            let stage = dir.join("stage");
            let target = dir.join("out.png");
            fs::write(&stage, b"new").unwrap();
            place_no_replace(&stage, &target, link, rename)
                .unwrap_or_else(|error| panic!("step chain {index}: {error}"));
            assert_eq!(fs::read(&target).unwrap(), b"new", "step chain {index}");

            fs::write(&target, b"original").unwrap();
            let second_stage = dir.join("second-stage");
            fs::write(&second_stage, b"newer").unwrap();
            let error = place_no_replace(&second_stage, &target, link, rename).unwrap_err();
            assert_eq!(
                error.kind(),
                io::ErrorKind::AlreadyExists,
                "step chain {index}"
            );
            assert_eq!(
                fs::read(&target).unwrap(),
                b"original",
                "step chain {index}"
            );
            fs::remove_dir_all(dir).unwrap();
        }
    }
    /// The `statfs` magic number of the filesystem holding `path`.
    fn filesystem_type(path: &Path) -> i64 {
        let stat = rustix::fs::statfs(path)
            .unwrap_or_else(|error| panic!("statfs {}: {error}", path.display()));
        stat.f_type
    }
    /// The real filesystem counterpart of `publish_falls_back_without_replacing`.
    #[test]
    #[ignore = "needs a FAT/exFAT directory in BIG_MEDIA_FAT_DIR"]
    fn fat_publish_without_hard_links() {
        // From linux/magic.h.
        const MSDOS_SUPER_MAGIC: i64 = 0x4d44;
        const EXFAT_SUPER_MAGIC: i64 = 0x2011_BAB0;
        let root = PathBuf::from(
            std::env::var_os("BIG_MEDIA_FAT_DIR")
                .expect("BIG_MEDIA_FAT_DIR must name a directory on a vfat or exfat mount"),
        );
        let filesystem = filesystem_type(&root);
        assert!(
            matches!(filesystem, MSDOS_SUPER_MAGIC | EXFAT_SUPER_MAGIC),
            "{} is not on vfat or exfat (f_type {filesystem:#x})",
            root.display()
        );

        let dir = root.join(format!("big-media-fat-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let probe = dir.join("probe");
        fs::write(&probe, b"").unwrap();
        let refused = fs::hard_link(&probe, dir.join("probe-link")).unwrap_err();
        assert_eq!(
            refused.raw_os_error(),
            Some(Errno::PERM.raw_os_error()),
            "{refused}"
        );
        fs::remove_file(probe).unwrap();

        let target = dir.join("out.png");
        let stage = StagedFile::new(&target).unwrap();
        fs::write(stage.path(), b"new").unwrap();
        stage.publish(&target).unwrap().into_io_result().unwrap();
        drop(stage);
        let empty_target = dir.join("empty.png");
        let stage = StagedFile::new(&empty_target).unwrap();
        stage
            .publish_copy(&empty_target)
            .unwrap()
            .into_io_result()
            .unwrap();
        drop(stage);
        let stage = StagedFile::new(&target).unwrap();
        fs::write(stage.path(), b"newer").unwrap();
        let error = stage.publish(&target).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
        drop(stage);

        assert_eq!(fs::read(&target).unwrap(), b"new");
        assert_eq!(fs::read(&empty_target).unwrap(), b"");
        let mut names: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        assert_eq!(names, ["empty.png", "out.png"], "staging left behind");
        fs::remove_dir_all(dir).unwrap();
    }
}
