// SPDX-License-Identifier: MIT
//! The program as a person starts it at a terminal.

#![cfg(test)]
#![cfg(not(miri))]

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// The command in `folder`, that no video card takes part in.
fn command(folder: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_big-media-converter"));
    command
        .arg0("big-video-converter")
        .current_dir(folder)
        .env("force_software", "1")
        .stdin(Stdio::null());
    command
}

fn film(folder: &Path, name: &OsStr, seconds: u32) -> PathBuf {
    let path = folder.join(name);
    let subtitles = folder.join("words.srt");
    std::fs::write(&subtitles, "1\n00:00:00,100 --> 00:00:00,900\nOlá\n").unwrap();
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-f", "lavfi", "-i"])
        .arg(format!("testsrc2=s=320x240:r=25:d={seconds}"))
        .arg("-i")
        .arg(&subtitles)
        .args(["-c:v", "mpeg4", "-c:s", "srt"])
        .args(["-metadata:s:s:0", "language=por"])
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success());
    std::fs::remove_file(subtitles).unwrap();
    path
}

fn names(folder: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(folder).unwrap();
    let mut names: Vec<_> = entries
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort_unstable();
    names
}

fn said(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn a_video_named_by_itself_is_converted() {
    let folder = tempfile::tempdir().unwrap();
    // Not UTF-8, as old disks have them.
    film(folder.path(), OsStr::from_bytes(b"can\xe7\xe3o.mkv"), 1);
    let run = || {
        command(folder.path())
            .arg(OsStr::from_bytes(b"can\xe7\xe3o.mkv"))
            .env("output_file", "new.mp4")
            .output()
            .unwrap()
    };
    let first = run();
    assert_eq!(first.status.code(), Some(0), "{first:?}");
    let path = |name: &str| folder.path().join(name).display().to_string();
    let wanted = format!(
        "Output file: {}\nSubtitles: {}\n",
        path("new.mp4"),
        path("new.por.srt")
    );
    assert_eq!(said(&first), wanted);
    assert!(first.stderr.is_empty(), "{first:?}");

    let second = run();
    assert!(said(&second).starts_with(&format!("Output file: {}", path("new-1.mp4"))));
}

#[test]
fn the_status_tells_what_went_wrong() {
    let folder = tempfile::tempdir().unwrap();
    film(folder.path(), OsStr::new("film.mkv"), 1);
    let status = |command: &mut Command| command.output().unwrap().status.code();
    let before = names(folder.path());
    let film = || {
        let mut command = command(folder.path());
        command.arg("film.mkv");
        command
    };
    assert_eq!(status(&mut command(folder.path())), Some(0), "the help");
    assert_eq!(status(film().env("video_quality", "best")), Some(2));
    assert_eq!(status(film().arg("other.mkv")), Some(2));
    assert_eq!(status(film().env("output_folder", "gone")), Some(1));
    assert_eq!(status(command(folder.path()).arg("gone.mkv")), Some(1));
    assert_eq!(names(folder.path()), before);
}

/// Guards: subprocess: which FFmpeg a person chose is the one that runs.
#[test]
fn the_ffmpeg_chosen_is_the_one_used() {
    let folder = tempfile::tempdir().unwrap();
    let shown = |program: &Path| {
        let mut command = command(folder.path());
        command.env("show_executable", "1");
        command.env("ffmpeg_executable", program).output().unwrap()
    };
    let own = folder.path().join("ffmpeg");
    std::os::unix::fs::symlink("/bin/true", &own).unwrap();
    assert_eq!(said(&shown(&own)), format!("{}\n", own.display()));
    assert_eq!(shown(Path::new("/bin/true")).status.code(), Some(2));
}

#[test]
fn an_interrupt_leaves_nothing_behind() {
    let folder = tempfile::tempdir().unwrap();
    film(folder.path(), OsStr::new("film.mkv"), 60);
    for (signal, status) in [("INT", 130), ("TERM", 143)] {
        let program = command(folder.path())
            .arg("film.mkv")
            .env("video_encoder", "h265")
            .env("preset", "veryslow")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        while names(folder.path()).len() == 1 {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let sent = Command::new("kill")
            .args(["-s", signal, &program.id().to_string()])
            .status()
            .unwrap();
        assert!(sent.success());
        let ended = program.wait_with_output().unwrap().status;
        assert_eq!((ended.code(), ended.signal()), (Some(status), None));
        assert_eq!(names(folder.path()), ["film.mkv"]);
    }
}
