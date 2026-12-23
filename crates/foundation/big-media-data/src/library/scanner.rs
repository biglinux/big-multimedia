//! Streaming discovery; unavailable files are never an instruction to delete rows.
use crate::error::Result;
pub use big_media_engines::media_files::AUDIO_EXTENSIONS;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Cancellation is checked between directory entries; a kernel filesystem call
/// itself is not forcibly interruptible by this cooperative API.
///
/// Returns the folders left out because the person may not read them, such as
/// the `lost+found` of a drive; `folder` itself is an error.
///
/// # Errors
///
/// `folder` is not a directory, the walk is cancelled or cannot read an
/// entry for another reason than its permissions, or `visit` fails.
pub fn visit_audio_files_cancellable(
    folder: &str,
    cancelled: &std::sync::atomic::AtomicBool,
    mut visit: impl FnMut(&Path) -> Result<()>,
) -> Result<Vec<PathBuf>> {
    if cancelled.load(std::sync::atomic::Ordering::Acquire) {
        return Err(crate::Error::Cancelled);
    }
    let folder = big_media_engines::url::media_path(folder);
    if !std::fs::metadata(&folder)?.is_dir() {
        return Err(crate::Error::invalid_argument(
            "folder",
            "choose an available directory",
        ));
    }
    let mut unreadable = Vec::new();
    for entry in ignore::WalkBuilder::new(&folder)
        .hidden(false)
        .ignore(false)
        .git_ignore(false)
        .git_global(false)
        .git_exclude(false)
        .follow_links(false)
        .filter_entry(|entry| {
            !crate::staging::is_staging_name(entry.file_name()) && !is_discarded(entry.file_name())
        })
        .build()
    {
        if cancelled.load(std::sync::atomic::Ordering::Acquire) {
            return Err(crate::Error::Cancelled);
        }
        let entry = match entry {
            Ok(entry) => entry,
            Err(error)
                if error.depth() != Some(0)
                    && error
                        .io_error()
                        .is_some_and(|io| io.kind() == std::io::ErrorKind::PermissionDenied) =>
            {
                unreadable.push(failed_path(&error).unwrap_or(&folder).to_owned());
                continue;
            }
            Err(_) => {
                return Err(crate::Error::internal(
                    "directory traversal incomplete; earlier import batches were preserved",
                ));
            }
        };
        if entry.file_type().is_some_and(|ty| ty.is_file())
            && big_media_engines::media_files::extension(entry.path())
                .is_some_and(|ext| AUDIO_EXTENSIONS.contains(&ext.as_str()))
        {
            visit(entry.path())?;
        }
    }
    Ok(unreadable)
}

/// The path the walk could not read, which `error` wraps in its depth.
fn failed_path(error: &ignore::Error) -> Option<&Path> {
    match error {
        ignore::Error::WithPath { path, .. } => Some(path),
        ignore::Error::WithDepth { err, .. } | ignore::Error::WithLineNumber { err, .. } => {
            failed_path(err)
        }
        _ => None,
    }
}

/// A drive's trash folder, or the `._` file macOS writes beside each song.
/// Other hidden names are the person's own and are scanned.
fn is_discarded(name: &OsStr) -> bool {
    let name = name.as_encoded_bytes();
    name.starts_with(b"._")
        || name == b".Trash"
        || name.eq_ignore_ascii_case(b"$RECYCLE.BIN")
        || name
            .strip_prefix(b".Trash-")
            .is_some_and(|uid| !uid.is_empty() && uid.iter().all(u8::is_ascii_digit))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_extensions_contains_common_formats() {
        for ext in ["mp3", "flac", "ogg", "opus", "wav", "m4a", "aac"] {
            assert!(
                AUDIO_EXTENSIONS.contains(&ext),
                "missing common audio extension: {ext}"
            );
        }
    }

    /// Files a killed writer left mid-write must never become tracks.
    #[test]
    fn scan_skips_staging_leftovers() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("song.mp3"), b"x").unwrap();
        std::fs::create_dir(folder.path().join(".big-media-1-0a1b")).unwrap();
        std::fs::write(folder.path().join(".big-media-1-0a1b/song.mp3"), b"x").unwrap();
        std::fs::write(folder.path().join(".big-media-1-x7Yz.mp3"), b"x").unwrap();
        std::fs::write(folder.path().join(".big-media-tags-x7Yz.flac"), b"x").unwrap();
        let mut found = Vec::new();
        visit_audio_files_cancellable(
            folder.path().to_str().unwrap(),
            &std::sync::atomic::AtomicBool::new(false),
            |path| {
                found.push(path.strip_prefix(folder.path()).unwrap().to_path_buf());
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(found, [Path::new("song.mp3")]);
    }

    #[test]
    fn scan_skips_deleted_songs() {
        let folder = tempfile::tempdir().unwrap();
        for name in [
            ".Trash/1000/files/song.mp3",
            ".Trash-1000/files/song.mp3",
            "$RECYCLE.BIN/S-1-5-21/song.mp3",
            "album/._song.mp3",
            "album/song.mp3",
            ".hidden/song.mp3",
            ".Trash-talk/song.mp3",
        ] {
            let path = folder.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"x").unwrap();
        }
        let mut found = Vec::new();
        visit_audio_files_cancellable(
            folder.path().to_str().unwrap(),
            &std::sync::atomic::AtomicBool::new(false),
            |path| {
                found.push(path.strip_prefix(folder.path()).unwrap().to_path_buf());
                Ok(())
            },
        )
        .unwrap();
        found.sort();
        assert_eq!(
            found,
            [".Trash-talk/song.mp3", ".hidden/song.mp3", "album/song.mp3"].map(Path::new)
        );
    }

    #[test]
    fn unreadable_folder_is_named() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        for name in ["a", "lost+found", "z"] {
            std::fs::create_dir(folder.path().join(name)).unwrap();
            std::fs::write(folder.path().join(name).join("song.mp3"), b"x").unwrap();
        }
        let locked = folder.path().join("lost+found");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let mut found = Vec::new();
        let walked = visit_audio_files_cancellable(
            folder.path().to_str().unwrap(),
            &std::sync::atomic::AtomicBool::new(false),
            |path| {
                found.push(path.strip_prefix(folder.path()).unwrap().to_path_buf());
                Ok(())
            },
        );
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        found.sort();
        assert_eq!(found, [Path::new("a/song.mp3"), Path::new("z/song.mp3")]);
        assert_eq!(walked.unwrap(), [locked]);
    }

    #[test]
    fn unreadable_root_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        std::fs::set_permissions(folder.path(), std::fs::Permissions::from_mode(0o000)).unwrap();
        let walked = visit_audio_files_cancellable(
            folder.path().to_str().unwrap(),
            &std::sync::atomic::AtomicBool::new(false),
            |_| Ok(()),
        );
        std::fs::set_permissions(folder.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(walked.is_err());
    }

    #[test]
    fn audio_extensions_no_video_formats() {
        for ext in ["mp4", "mkv", "avi", "mov", "webm"] {
            assert!(
                !AUDIO_EXTENSIONS.contains(&ext),
                "video extension should not be in AUDIO_EXTENSIONS: {ext}"
            );
        }
    }
}
