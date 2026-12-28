// SPDX-License-Identifier: MIT
//! Jobs asked of the program, as a window asks them.

#![cfg(test)]
#![cfg(not(miri))]

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use big_media_convert::{
    Cancel, Converted, Converter, CutUse, Cuts, Effects, Encoder, Entry, Error, FfmpegOptions,
    Format, Job, News, Originals, Output, Picture, PictureCodec, PictureEncoding, Quality, Sound,
    Speed, Subtitles, VideoEntry, VideoFormat, VideoJob, VideoOutput,
};

fn converter() -> Converter {
    Converter::at(env!("CARGO_BIN_EXE_big-media-converter").into())
}

fn sound(path: &Path, seconds: u32) {
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-f", "lavfi", "-i"])
        .arg(format!("sine=d={seconds}"))
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
}

fn job(paths: &[&Path]) -> Job {
    let entry = |path: &&Path| Entry {
        path: path.to_path_buf(),
        track: None,
        cuts: Vec::new(),
    };
    Job {
        entries: paths.iter().map(entry).collect(),
        output: Output {
            format: Format::Flac,
            bitrate: None,
            bitrate_follows_channels: false,
            channels: None,
            sample_rate: None,
            allow_precision_loss: false,
            folder: None,
        },
        effects: Effects::NONE,
        cuts: Cuts {
            used_for: CutUse::Together,
            in_marked_order: false,
        },
        join: false,
        originals: Originals::Keep,
    }
}

#[test]
fn a_window_hears_all_of_a_job() {
    let folder = tempfile::tempdir().unwrap();
    // Not UTF-8, as old disks have them.
    let source = folder.path().join(OsStr::from_bytes(b"can\xe7\xe3o.wav"));
    sound(&source, 2);
    let gone = folder.path().join("gone.wav");
    let mut job = job(&[&source, &gone]);
    job.originals = Originals::Delete;
    let told = Mutex::new(Vec::new());
    let outcomes = converter().run(job, &Cancel::default(), &|news| {
        told.lock().unwrap().push(news);
    });
    let made = outcomes[0].as_ref().unwrap();
    assert_eq!(made.outputs, [source.with_extension("flac")]);
    assert!(made.outputs[0].exists() && !source.exists());
    assert!(!made.original.as_ref().unwrap().is_kept);
    assert!(outcomes[1].is_err());

    let told = told.into_inner().unwrap();
    let has = |is_it: fn(&News<Converted>) -> bool| told.iter().any(is_it);
    assert!(has(
        |news| matches!(news, News::Log { entry: 0, line } if line.starts_with("$ ffmpeg "))
    ));
    assert!(has(
        |news| matches!(news, News::Progress(one) if one.entry == 0 && one.fraction == 1.0)
    ));
    assert!(has(|news| matches!(news, News::Finished(0, Ok(_)))));
    assert!(has(|news| matches!(news, News::Finished(1, Err(_)))));
}

#[test]
fn letting_go_stops_the_program() {
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("long.wav");
    sound(&source, 60);
    let mut job = job(&[&source]);
    job.effects.speed = 0.1;
    job.output.format = Format::Opus;
    let cancel = Cancel::default();
    let outcomes = converter().run(job, &cancel, &|news| {
        if matches!(news, News::Progress(_)) {
            cancel.cancel();
        }
    });
    assert_eq!(outcomes, [Err(Error::Cancelled)]);
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
}

#[test]
fn a_skipped_video_stops_no_other() {
    let folder = tempfile::tempdir().unwrap();
    let video = |name: &str| {
        let path = folder.path().join(name);
        let status = Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-f", "lavfi", "-i"])
            .args(["testsrc2=s=320x240:d=1", "-c:v", "mpeg4"])
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        path
    };
    let output = VideoOutput {
        format: VideoFormat::Mkv,
        picture: Picture::Kept,
        encoder: Encoder::Processor,
        is_decoded_apart: false,
        sound: Sound::Kept,
        effects: Effects::NONE,
        subtitles: Subtitles::Inside,
        marked: Cuts {
            used_for: CutUse::Together,
            in_marked_order: false,
        },
        folder: None,
        name: None,
        limit: None,
        options: FfmpegOptions::default(),
        encoder_options: BTreeMap::new(),
    };
    let entry = |name| VideoEntry::new(video(name), output.clone());
    let mut job = VideoJob {
        entries: ["one.avi", "two.avi", "three.avi"].map(entry).to_vec(),
        originals: Originals::Keep,
        needed: Vec::new(),
    };
    job.entries[1].output.picture = Picture::Encoded(PictureEncoding {
        codec: PictureCodec::Av1,
        is_large_in_hevc: false,
        is_forced: false,
        quality: Quality::Highest,
        speed: Speed::Slowest,
        fit: None,
        rate: None,
    });
    let cancel = Cancel::default();
    // Known before the program listens, and told while it works.
    cancel.skip(0);
    let outcomes = converter().convert_videos(job, &cancel, &|news| {
        if matches!(news, News::Log { entry: 1, .. }) {
            cancel.skip(1);
        }
    });
    let is_made: Vec<_> = outcomes.iter().map(Result::is_ok).collect();
    assert_eq!(is_made, [false, false, true]);
    assert_eq!(outcomes[1], Err(Error::Cancelled));
}

#[test]
fn a_crash_keeps_what_was_done() {
    let folder = tempfile::tempdir().unwrap();
    let program = folder.path().join("crashes");
    let done = r#"{"News":{"Finished":[0,{"Ok":{"outputs":[{"Unix":[47,97]}],"warnings":[],"notes":[],"original":null}}]}}"#;
    std::fs::write(
        &program,
        format!("#!/bin/sh\nread -r job\necho '{done}'\nexit 3\n"),
    )
    .unwrap();
    std::fs::set_permissions(&program, PermissionsExt::from_mode(0o700)).unwrap();
    let asked = job(&[Path::new("/a.wav"), Path::new("/b.wav")]);
    let outcomes = Converter::at(program).run(asked, &Cancel::default(), &|_| {});
    assert_eq!(outcomes[0].as_ref().unwrap().outputs, [PathBuf::from("/a")]);
    let Err(Error::Failed { details, .. }) = &outcomes[1] else {
        panic!("{:?}", outcomes[1]);
    };
    assert!(details.contains("exit status: 3"), "{details}");
}
