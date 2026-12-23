//! Triage file operations for Files mode: the multi-select batch action bar and
//! the move / rename helpers. Destructive or launch-style actions (send to
//! converter, trash) are emitted to the shell (which owns messages + process
//! spawning); move and rename are filesystem ops done here, followed by a
//! folder re-scan. All act on the current `selection` (batch) or a single path.

use big_gtk_kit::tooltip;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use big_gtk_kit::file_dialog::{self, FileRequest};
use big_media_data::staging::StagedFile;
use big_media_engines::media_files::extension;
use big_media_widgets::layout::name_prompt::{BigNamePromptSpec, prompt_name_with_reply};
use big_os_kit::file_io::rename_no_replace;

use super::{BrowserState, Refocus, VideoBrowserSidebarOutput};
use crate::i18n::{i18n, ni18n};
use crate::media::playlist;

/// "{n} selected" label text for the batch bar.
pub(super) fn selection_count_text(n: usize) -> String {
    ni18n("{} selected", "{} selected", n as u64).replace("{}", &n.to_string())
}

/// Bottom batch-action bar shown while in triage (select) mode: a live count and
/// the actions that operate on the whole selection.
pub(super) fn build_batch_bar(state: &Rc<BrowserState>) {
    let count = state.selection.borrow().len();
    let bar = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .margin_start(8)
        .margin_end(8)
        .margin_top(4)
        .margin_bottom(8)
        .css_classes(["toolbar"])
        .build();

    let count_label = gtk::Label::builder()
        .label(selection_count_text(count))
        .halign(gtk::Align::Start)
        .css_classes(["dim-label", "caption"])
        .build();
    bar.append(&count_label);
    state.select_count_label.replace(Some(count_label));

    let actions = gtk::Box::builder()
        .spacing(4)
        .halign(gtk::Align::Center)
        .build();
    actions.append(&batch_button(
        state,
        "camera-video-symbolic",
        &i18n("Send to converter"),
        |state, sel| {
            let _ = state
                .sender
                .output(VideoBrowserSidebarOutput::SendToConverter(sel));
        },
    ));
    actions.append(&batch_button(
        state,
        "folder-drag-accept-symbolic",
        &i18n("Move to folder…"),
        move_to_folder,
    ));
    actions.append(&batch_button(
        state,
        "list-add-symbolic",
        &i18n("Add to Playlist"),
        |state, sel| {
            let _ = state.sender.output(VideoBrowserSidebarOutput::Enqueue(sel));
        },
    ));
    actions.append(&batch_button(
        state,
        "user-trash-symbolic",
        &i18n("Move to Trash"),
        |state, sel| {
            let _ = state
                .sender
                .output(VideoBrowserSidebarOutput::TrashFiles(sel));
        },
    ));

    let done = tooltip::icon_button("window-close-symbolic", &i18n("Done"), &["flat"]);
    done.connect_clicked({
        let state = state.clone();
        move |_| state.set_select_mode(false)
    });
    actions.append(&done);

    bar.append(&actions);
    if let Some(panel) = state.container() {
        panel.append(&bar);
    }
}

/// A flat batch-action button: snapshots the selection and, if non-empty, runs
/// `action` then leaves select mode.
fn batch_button(
    state: &Rc<BrowserState>,
    icon: &str,
    label: &str,
    action: impl Fn(&Rc<BrowserState>, Vec<String>) + 'static,
) -> gtk::Button {
    let action_button = tooltip::icon_button(icon, label, &["flat"]);
    action_button.connect_clicked({
        let state = state.clone();
        move |_| {
            // In listing order: the selection set has none.
            let selected_paths: Vec<String> = {
                let selection = state.selection.borrow();
                state
                    .entries
                    .borrow()
                    .iter()
                    .filter(|path| selection.contains(*path))
                    .cloned()
                    .collect()
            };
            if selected_paths.is_empty() {
                return;
            }
            action(&state, selected_paths);
            state.set_select_mode(false);
        }
    });
    action_button
}

/// Pick a destination folder, move `paths` into it, re-scan, and report.
pub(super) fn move_to_folder(state: &Rc<BrowserState>, paths: Vec<String>) {
    let Some(window) = state.window() else {
        return;
    };
    let state = state.clone();
    file_dialog::present(
        Some(window.upcast_ref::<gtk::Window>()),
        FileRequest::select_folder().titled(i18n("Move to Folder")),
        move |answer| {
            let Some(dest) = file_dialog::local_path(answer) else {
                return;
            };
            // File moves (incl. cross-device copy of large videos) run off-thread.
            let state = state.clone();
            let drain = big_media_data::background::track_operation();
            big_media_components::player_chrome::spawn_blocking_result(
                move || {
                    let _drain = drain;
                    let mut moved = Vec::new();
                    let mut failed = 0_usize;
                    for src in &paths {
                        match move_file(src, &dest) {
                            Ok(to) => moved.push((
                                src.clone(),
                                big_media_engines::url::path_text(&to).into_owned(),
                            )),
                            Err(_) => failed += 1,
                        }
                    }
                    (moved, failed)
                },
                move |(moved, failed): (Vec<(String, String)>, usize)| {
                    notify_move_failures(&state, moved.len(), failed);
                    if !moved.is_empty() {
                        let _ = state
                            .sender
                            .output(VideoBrowserSidebarOutput::Renamed(moved));
                    }
                    state.refresh_current_folder();
                },
            );
        },
    );
}

/// Rename a single file via a small dialog, then re-scan.
pub(super) fn rename_file(state: &Rc<BrowserState>, path: &str) {
    let Some(window) = state.window() else {
        return;
    };
    let old = big_media_engines::url::media_path(path).into_owned();
    let Some(parent) = old.parent().map(Path::to_path_buf) else {
        return;
    };
    let current_name = old
        .file_name()
        .map_or_default(|n| n.to_string_lossy().into_owned());

    let selected = name_without_extension(&current_name);
    let spec = BigNamePromptSpec {
        title: i18n("Rename"),
        description: Some(i18n("Choose a new file name.")),
        entry_title: i18n("New name"),
        prefill: current_name,
        accept_label: i18n("Rename"),
        content_width: 460,
        content_height: 240,
    };
    let state = Rc::downgrade(state);
    prompt_name_with_reply(
        Some(window.upcast_ref()),
        &spec,
        selected,
        {
            let old = old.clone();
            move |input| accepted_rename_name(input, &old)
        },
        move |new_name, reply| {
            let state = state.clone();
            let old = old.clone();
            let dest = parent.join(&new_name);
            // Where the filesystem cannot refuse a replacing rename, this copies.
            let drain = big_media_data::background::track_operation();
            big_media_components::player_chrome::spawn_blocking_result(
                move || {
                    let _drain = drain;
                    let result = move_no_replace(&old, &dest);
                    (old, dest, result)
                },
                move |(old, dest, result)| {
                    let Some(state) = state.upgrade() else {
                        reply.close();
                        return;
                    };
                    match result {
                        Ok(()) => {
                            let renamed = (
                                big_media_engines::url::path_text(&old).into_owned(),
                                big_media_engines::url::path_text(&dest).into_owned(),
                            );
                            // The prompt has the keyboard until it closes.
                            state
                                .refocus
                                .replace(Some(Refocus::File(renamed.1.clone())));
                            let _ = state
                                .sender
                                .output(VideoBrowserSidebarOutput::Renamed(vec![renamed]));
                            state.refresh_current_folder();
                            reply.close();
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                            let _ = state.sender.output(VideoBrowserSidebarOutput::Notify(i18n(
                                "A file with that name already exists",
                            )));
                        }
                        Err(_) => {
                            let _ = state
                                .sender
                                .output(VideoBrowserSidebarOutput::Notify(i18n("Rename failed")));
                        }
                    }
                },
            );
        },
    );
}

/// The new name typed for `old`, `None` when no file can have it. A name with
/// no media extension keeps the old one: without it the file would leave the
/// panel.
fn accepted_rename_name(input: &str, old: &Path) -> Option<String> {
    let name = input.trim();
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\0') {
        return None;
    }
    let is_media = |name: &Path| {
        extension(name).is_some_and(|known| {
            [playlist::VIDEO_EXTENSIONS, playlist::AUDIO_EXTENSIONS]
                .iter()
                .any(|kind| kind.contains(&known.as_str()))
        })
    };
    // In the file's own case.
    let kept = old
        .extension()
        .filter(|_| is_media(old) && !is_media(Path::new(name)));
    Some(kept.map_or_else(
        || name.to_string(),
        |extension| format!("{name}.{}", extension.display()),
    ))
}

/// How many characters of `name` come before its extension.
fn name_without_extension(name: &str) -> i32 {
    let stem = Path::new(name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(name);
    i32::try_from(stem.chars().count()).unwrap_or(-1)
}

/// Move `src` into `dest_dir`, keeping its name and never replacing a file
/// there; the path it has now.
fn move_file(src: &str, dest_dir: &Path) -> std::io::Result<PathBuf> {
    let src_path = &*big_media_engines::url::media_path(src);
    let name = src_path
        .file_name()
        .ok_or_else(|| std::io::Error::other("no file name"))?;
    let dest = dest_dir.join(name);
    if dest == src_path {
        return Ok(dest);
    }
    move_no_replace(src_path, &dest)?;
    Ok(dest)
}

/// Rename `src` to `dest`, failing with `AlreadyExists` instead of replacing
/// it. Copies across filesystems, and where the filesystem cannot refuse a
/// replacing rename (`EINVAL` on some FUSE and NFS mounts).
fn move_no_replace(src: &Path, dest: &Path) -> std::io::Result<()> {
    match rename_no_replace(src, dest) {
        Err(error) if matches!(error.raw_os_error(), Some(libc::EXDEV | libc::EINVAL)) => {
            move_by_copy(src, dest)
        }
        result => result,
    }
}

/// Copy `src` to the absent `dest` through staging that a killed copy leaves
/// out of sight, and remove `src` only once the copy and its directory entry
/// are on disk. The copy keeps the source's modification time and mode, so
/// sorting by date and access stay as they were.
fn move_by_copy(src: &Path, dest: &Path) -> std::io::Result<()> {
    // Copying a large video takes minutes; refuse a taken name before it.
    if dest.symlink_metadata().is_ok() {
        return Err(std::io::ErrorKind::AlreadyExists.into());
    }
    let stage = StagedFile::new(dest)?;
    let mut staged = std::fs::OpenOptions::new().write(true).open(stage.path())?;
    let mut source = std::fs::File::open(src)?;
    std::io::copy(&mut source, &mut staged)?;
    let metadata = source.metadata()?;
    // FAT and some network mounts store neither; the move goes on without them.
    let _ = staged.set_permissions(metadata.permissions());
    if let Ok(modified) = metadata.modified() {
        let _ = staged.set_times(std::fs::FileTimes::new().set_modified(modified));
    }
    drop(staged);
    stage.publish_copy(dest)?.into_io_result()?;
    std::fs::remove_file(src)
}

/// Say when some files of a batch move failed; the folder view already shows
/// what moved.
fn notify_move_failures(state: &Rc<BrowserState>, moved: usize, failed: usize) {
    if failed == 0 {
        return;
    }
    let total = moved + failed;
    // One plural form agrees with one number, so the message counts in the total.
    let notification_message = ni18n(
        "Could not move {failed} of {total} file",
        "Could not move {failed} of {total} files",
        total as u64,
    )
    .replace("{failed}", &failed.to_string())
    .replace("{total}", &total.to_string());
    let _ = state
        .sender
        .output(VideoBrowserSidebarOutput::Notify(notification_message));
}

impl BrowserState {
    /// Re-scan the browsed folder after a filesystem change (move / rename /
    /// trash), and let the next search read the disk again.
    pub(super) fn refresh_current_folder(self: &Rc<Self>) {
        self.scanned.borrow_mut().clear();
        let folder = self.folder.borrow().clone();
        if let Some(folder) = folder {
            self.navigate_to_folder(&folder);
        } else {
            self.rebuild();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::path::{Path, PathBuf};

    use super::{
        accepted_rename_name, move_by_copy, move_file, move_no_replace, name_without_extension,
    };

    fn test_directory(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bvp-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn entry_names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// A killed copy must leave nothing under the final name: the source is
    /// a FIFO, so the copy is held open while the destination is inspected.
    #[test]
    fn cross_device_move_hides_partial_copies() {
        let dir = test_directory("cross-device");
        let (src, dest) = (dir.join("in.mp4"), dir.join("out").join("in.mp4"));
        std::fs::create_dir(dir.join("out")).unwrap();
        let fifo = std::ffi::CString::new(src.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: `fifo` is a NUL-terminated path bound for the whole call.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let mover = std::thread::spawn({
            let (src, dest) = (src.clone(), dest.clone());
            move || move_by_copy(&src, &dest)
        });
        let mut writer = std::fs::OpenOptions::new().write(true).open(&src).unwrap();
        assert!(
            !dest.exists(),
            "a partial copy is visible under the final name"
        );
        writer.write_all(b"video").unwrap();
        drop(writer);
        mover.join().unwrap().unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"video");
        assert!(!src.exists());
        assert_eq!(entry_names(&dir.join("out")), ["in.mp4"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cross_device_move_carries_empty_files() {
        let dir = test_directory("cross-device-empty");
        let (src, dest) = (dir.join("in.mp4"), dir.join("out").join("in.mp4"));
        std::fs::create_dir(dir.join("out")).unwrap();
        std::fs::write(&src, b"").unwrap();
        let modified = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
        let file = std::fs::File::options().write(true).open(&src).unwrap();
        file.set_times(std::fs::FileTimes::new().set_modified(modified))
            .unwrap();
        file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o640))
            .unwrap();
        drop(file);
        move_by_copy(&src, &dest).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"");
        let moved = std::fs::metadata(&dest).unwrap();
        assert_eq!(moved.modified().unwrap(), modified);
        assert_eq!(
            std::os::unix::fs::PermissionsExt::mode(&moved.permissions()) & 0o777,
            0o640
        );
        assert!(!src.exists());
        assert_eq!(entry_names(&dir.join("out")), ["in.mp4"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cross_device_move_keeps_an_existing_destination() {
        let dir = test_directory("cross-device-taken");
        let (src, dest) = (dir.join("in.mp4"), dir.join("out").join("in.mp4"));
        std::fs::create_dir(dir.join("out")).unwrap();
        std::fs::write(&src, b"new").unwrap();
        std::fs::write(&dest, b"kept").unwrap();
        let error = move_by_copy(&src, &dest).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&src).unwrap(), b"new");
        assert_eq!(std::fs::read(&dest).unwrap(), b"kept");
        assert_eq!(entry_names(&dir.join("out")), ["in.mp4"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rename_and_move_keep_existing_files() {
        let dir = std::env::temp_dir().join(format!("bvp-noreplace-{}", std::process::id()));
        let sub = dir.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let (a, b) = (dir.join("a.mp4"), dir.join("b.mp4"));
        std::fs::write(&a, b"a").unwrap();
        std::fs::write(&b, b"b").unwrap();
        std::fs::write(sub.join("a.mp4"), b"kept").unwrap();

        let err = move_no_replace(&a, &b).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert!(move_file(a.to_str().unwrap(), &sub).is_err());
        assert_eq!(std::fs::read(&b).unwrap(), b"b");
        assert_eq!(std::fs::read(sub.join("a.mp4")).unwrap(), b"kept");

        move_no_replace(&a, &dir.join("c.mp4")).unwrap();
        assert!(!a.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The name is taken while the copy runs, held open by a FIFO source.
    #[test]
    fn failed_publish_keeps_the_source() {
        let dir = tempfile::tempdir().unwrap();
        let (src, dest) = (dir.path().join("a.mp4"), dir.path().join("b.mp4"));
        let fifo = std::ffi::CString::new(src.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: `fifo` is a NUL-terminated path bound for the whole call.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let mover = std::thread::spawn({
            let (src, dest) = (src.clone(), dest.clone());
            move || move_by_copy(&src, &dest)
        });
        let writer = std::fs::OpenOptions::new().write(true).open(&src).unwrap();
        std::fs::write(&dest, b"kept").unwrap();
        drop(writer);
        let error = mover.join().unwrap().unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        assert!(src.exists());
        assert_eq!(std::fs::read(&dest).unwrap(), b"kept");
        assert_eq!(entry_names(dir.path()), ["a.mp4", "b.mp4"]);
    }

    #[test]
    fn rename_name_accepts_trimmed_file_names() {
        let old = Path::new("/v/Broken.mp4");
        assert_eq!(
            accepted_rename_name("  renamed video.mp4  ", old).as_deref(),
            Some("renamed video.mp4")
        );
    }

    /// Without its extension the file would leave the panel.
    #[test]
    fn rename_keeps_the_extension_not_typed() {
        use std::os::unix::ffi::OsStrExt as _;
        let old = Path::new("/v/Broken.MP4");
        for (typed, name) in [
            ("foo", "foo.MP4"),
            ("Part 1.5", "Part 1.5.MP4"),
            ("foo.mkv", "foo.mkv"),
        ] {
            assert_eq!(accepted_rename_name(typed, old).as_deref(), Some(name));
        }
        let song = Path::new("/v/song.mp3");
        assert_eq!(
            accepted_rename_name("foo", song).as_deref(),
            Some("foo.mp3")
        );
        let latin1 = std::ffi::OsStr::from_bytes(b"/v/F\xe9rias.mp4");
        assert_eq!(
            accepted_rename_name("Férias", Path::new(latin1)).as_deref(),
            Some("Férias.mp4")
        );
        let bare = Path::new("/v/recording");
        assert_eq!(accepted_rename_name("foo", bare).as_deref(), Some("foo"));
        assert_eq!(name_without_extension("Férias.mp4"), 6);
        assert_eq!(name_without_extension("recording"), 9);
    }

    #[test]
    fn rename_rejects_empty_and_traversal() {
        let old = Path::new("/v/Broken.mp4");
        for input in ["", "   ", ".", "..", "nested/name.mp4", "bad\0name.mp4"] {
            assert_eq!(accepted_rename_name(input, old), None);
        }
    }
}
