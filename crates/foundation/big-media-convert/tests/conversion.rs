// SPDX-License-Identifier: MIT
//! Whole jobs with the FFmpeg installed, judged by the files they leave.

#![cfg(test)]
#![cfg(not(miri))]

use std::ffi::OsStr;
use std::io::Write as _;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use big_media_convert::{
    Cancel, Channels, Converted, Cut, CutUse, Cuts, Effects, Entry, Error, Format, Job, Originals,
    Outcome, Output, Progress, Track, run,
};
use serde_json::Value;

const RATE: usize = 48_000;

fn ffmpeg(arguments: &[&str], output: &Path) {
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-y"])
        .args(arguments)
        .arg(output)
        .status()
        .unwrap();
    assert!(status.success());
}

/// A stereo sound whose every moment differs, tagged, at `path`.
fn sweep(path: &Path, seconds: f64) {
    let left = "0.4*sin(2*PI*t*(200+50*t))";
    let source = format!("aevalsrc={left}|0.3*sin(2*PI*700*t):s={RATE}:d={seconds}");
    let tags = ["-metadata", "title=Sweep", "-metadata", "artist=Nobody"];
    let precision = ["-af", "aformat=sample_fmts=s16"];
    ffmpeg(
        &[&["-f", "lavfi", "-i", &source][..], &precision, &tags].concat(),
        path,
    );
}

/// Samples of the file at `path`, both channels in a row.
fn samples(path: &Path) -> Vec<i16> {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-map", "0:a:0", "-f", "s16le", "-c:a", "pcm_s16le", "-"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let pairs = output.stdout.as_chunks::<2>().0;
    pairs.iter().map(|&pair| i16::from_le_bytes(pair)).collect()
}

fn probe(path: &Path) -> Value {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_format",
            "-show_streams",
            "-of",
            "json",
        ])
        .arg(path)
        .output()
        .unwrap();
    serde_json::from_slice(&output.stdout).unwrap()
}

fn sound(path: &Path) -> Value {
    let report = probe(path);
    let streams = report["streams"].as_array().unwrap();
    let is_sound = |stream: &&Value| stream["codec_type"] == "audio";
    streams.iter().find(is_sound).unwrap().clone()
}

/// The tag `name`, which Ogg keeps with the stream.
fn tag(path: &Path, name: &str) -> Option<String> {
    let report = probe(path);
    let sound = sound(path);
    let tags = [&report["format"]["tags"], &sound["tags"]].map(Value::as_object);
    tags.into_iter().flatten().find_map(|tags| {
        let (_, value) = tags
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))?;
        value.as_str().map(str::to_owned)
    })
}

fn seconds(path: &Path) -> f64 {
    let duration = &probe(path)["format"]["duration"];
    duration.as_str().unwrap().parse().unwrap()
}

fn cut(start: f64, stop: f64) -> Cut {
    Cut { start, stop }
}

fn entry(path: &Path, cuts: &[Cut]) -> Entry {
    Entry {
        path: path.to_owned(),
        track: None,
        cuts: cuts.to_vec(),
    }
}

fn job(format: Format, entries: Vec<Entry>) -> Job {
    Job {
        entries,
        output: Output {
            format,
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

fn outcomes(job: &Job) -> Vec<Outcome> {
    run(job, &Cancel::default(), &|_| {}, &|path| {
        std::fs::remove_file(path)
    })
}

/// The result of a job whose first entry has to succeed.
fn converted(job: &Job) -> Converted {
    outcomes(job).swap_remove(0).unwrap()
}

/// The one file a job makes.
fn output(job: &Job) -> PathBuf {
    let [output] = converted(job).outputs.try_into().unwrap();
    output
}

fn failure(job: &Job) -> String {
    match outcomes(job).swap_remove(0) {
        Err(Error::Failed { message, .. }) => message,
        other => panic!("{other:?}"),
    }
}

/// The part of `whole` that `cut` covers.
fn part(whole: &[i16], cut: Cut) -> &[i16] {
    let place = |seconds: f64| 2 * (seconds * RATE as f64).round() as usize;
    &whole[place(cut.start)..place(cut.stop)]
}

#[test]
fn every_format_keeps_sound_tags_and_image() {
    let folder = tempfile::tempdir().unwrap();
    let plain = folder.path().join("plain.flac");
    sweep(&plain, 2.0);
    let source = folder.path().join("song.flac");
    let image = ["-f", "lavfi", "-i", "color=red:s=32x32:d=1:r=1"];
    let attached = [
        "-map",
        "0",
        "-map",
        "1",
        "-c:v",
        "png",
        "-disposition:v",
        "attached_pic",
    ];
    let inputs = ["-i", plain.to_str().unwrap()];
    ffmpeg(&[&inputs[..], &image, &attached].concat(), &source);
    for (format, codec, takes_image) in [
        (Format::Mp3, "mp3", true),
        (Format::Flac, "flac", true),
        (Format::Ogg, "vorbis", false),
        (Format::Wav, "pcm_s16le", false),
        (Format::M4a, "aac", true),
        (Format::Opus, "opus", false),
        (Format::Original, "flac", true),
    ] {
        let made = converted(&job(format, vec![entry(&source, &[])]));
        let path = &made.outputs[0];
        let sound = sound(path);
        assert_eq!(sound["codec_name"], codec);
        assert_eq!(sound["sample_rate"], "48000");
        assert_eq!(sound["channels"], 2);
        assert_eq!(tag(path, "title").as_deref(), Some("Sweep"), "{format:?}");
        assert!((seconds(path) - 2.0).abs() < 0.06, "{format:?}");
        let has_image = probe(path)["streams"].as_array().unwrap().len() == 2;
        assert_eq!(has_image, takes_image, "{format:?}");
        let tells = made.notes.iter().any(|note| note.starts_with("Artwork"));
        assert_eq!(tells, !takes_image, "{format:?}");
        if matches!(format, Format::Flac | Format::Wav | Format::Original) {
            assert!(samples(path) == samples(&source), "{format:?}");
        }
    }
}

#[test]
fn cuts_are_exact_to_the_sample() {
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("song.flac");
    sweep(&source, 10.0);
    let whole = samples(&source);
    // Most of the file, two parts that touch, one from its start; then little
    // of it, which is opened once a part.
    let most = [cut(0.0, 3.0), cut(3.0, 4.1234), cut(5.000_01, 9.5)];
    let little = [cut(1.0, 1.3), cut(8.0, 8.50001)];
    for cuts in [&most[..], &little] {
        let made = output(&job(Format::Wav, vec![entry(&source, cuts)]));
        let expected: Vec<i16> = cuts
            .iter()
            .flat_map(|&cut| part(&whole, cut))
            .copied()
            .collect();
        assert!(samples(&made) == expected, "{cuts:?}");
    }

    let backwards = [cut(8.0, 8.5), cut(1.0, 1.3)];
    let mut marked = job(Format::Wav, vec![entry(&source, &backwards)]);
    marked.cuts.in_marked_order = true;
    let expected = [part(&whole, backwards[0]), part(&whole, backwards[1])].concat();
    assert!(samples(&output(&marked)) == expected, "marked");

    let mut removed = job(Format::Wav, vec![entry(&source, &most)]);
    removed.cuts.used_for = CutUse::Remove;
    let expected = [
        part(&whole, cut(4.1234, 5.000_01)),
        part(&whole, cut(9.5, 10.0)),
    ]
    .concat();
    assert!(samples(&output(&removed)) == expected, "removed");

    let mut separate = job(Format::Wav, vec![entry(&source, &most)]);
    separate.cuts.used_for = CutUse::Separate;
    let made = converted(&separate).outputs;
    assert_eq!(made.len(), 3);
    for ((path, cut), number) in made.iter().zip(most).zip(1..) {
        let name = path.file_name().unwrap().to_str().unwrap();
        assert_eq!(name, format!("song_segment{number}.wav"));
        assert!(samples(path) == part(&whole, cut), "{number}");
    }
}

#[test]
fn hundreds_of_cuts_out_of_order_lose_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("song.wav");
    sweep(&source, 10.0);
    let whole = samples(&source);
    let cuts: Vec<Cut> = (0..300)
        .rev()
        .map(|number| cut(f64::from(number) / 30.0, f64::from(number) / 30.0 + 0.01))
        .collect();
    let mut job = job(Format::Wav, vec![entry(&source, &cuts)]);
    job.cuts.in_marked_order = true;
    let expected: Vec<i16> = cuts
        .iter()
        .flat_map(|&cut| part(&whole, cut))
        .copied()
        .collect();
    assert!(samples(&output(&job)) == expected, "job");
}

/// Seconds are the player's clock, which runs before a late sound starts.
#[test]
fn cuts_of_a_late_sound_follow_the_clock() {
    let folder = tempfile::tempdir().unwrap();
    let plain = folder.path().join("plain.wav");
    sweep(&plain, 10.0);
    let source = folder.path().join("film.mkv");
    let picture = [
        "-f",
        "lavfi",
        "-i",
        "color=s=32x32:d=11:r=10",
        "-itsoffset",
        "1",
    ];
    let sound = ["-i", plain.to_str().unwrap(), "-c:a", "flac"];
    ffmpeg(&[&picture[..], &sound].concat(), &source);
    let whole = samples(&plain);
    let cuts = [cut(2.0, 6.0), cut(7.0, 10.0)];
    let made = output(&job(Format::Wav, vec![entry(&source, &cuts)]));
    let expected = [part(&whole, cut(1.0, 5.0)), part(&whole, cut(6.0, 9.0))].concat();
    // Matroska rounds the start of a packet to a millisecond.
    let made = samples(&made);
    assert!(made.len().abs_diff(expected.len()) <= 2 * 2 * RATE / 1000);
    let shift = (0..=200_usize).any(|shift| {
        let same = 2 * RATE;
        made[..same] == expected[shift..shift + same]
            || made[shift..shift + same] == expected[..same]
    });
    assert!(shift);
}

#[test]
fn joined_files_fit_the_first() {
    let folder = tempfile::tempdir().unwrap();
    let first = folder.path().join("first.flac");
    sweep(&first, 1.0);
    let second = folder.path().join("second.wav");
    let tone = "sine=frequency=300:sample_rate=44100:duration=2";
    ffmpeg(&["-f", "lavfi", "-i", tone], &second);
    for format in [Format::Flac, Format::Mp3] {
        let mut job = job(
            format,
            vec![entry(&first, &[]), entry(&second, &[cut(0.5, 1.5)])],
        );
        job.join = true;
        let outcomes = outcomes(&job);
        let [Ok(one), Ok(other)] = &outcomes[..] else {
            panic!("{outcomes:?}");
        };
        let path = &one.outputs[0];
        let name = path.file_name().unwrap().to_str().unwrap();
        assert!(name.starts_with("first-joined."));
        assert_eq!(other.notes, [format!("Joined into {name}")]);
        assert!((seconds(path) - 2.0).abs() < 0.06);
        assert_eq!(sound(path)["sample_rate"], "48000");
        assert_eq!(sound(path)["channels"], 2);
        assert_eq!(tag(path, "artist").as_deref(), Some("Nobody"));
        assert_eq!(tag(path, "title"), None);
    }
}

#[test]
fn channels_and_rate_are_what_was_chosen() {
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("film.flac");
    let six = "anoisesrc=d=1:a=0.1,aformat=channel_layouts=5.1";
    ffmpeg(&["-f", "lavfi", "-i", six], &source);
    let mut job = job(Format::Mp3, vec![entry(&source, &[])]);
    assert!(failure(&job).starts_with("MP3 supports mono or stereo"));
    job.output.channels = Some(Channels::Mono);
    job.output.sample_rate = Some(22_050);
    job.output.bitrate = Some(64);
    job.output.bitrate_follows_channels = true;
    let path = output(&job);
    assert_eq!(sound(&path)["channels"], 1);
    assert_eq!(sound(&path)["sample_rate"], "22050");
    assert_eq!(sound(&path)["bit_rate"], "32000");
}

fn loudness(path: &Path) -> f64 {
    let output = Command::new("ffmpeg")
        .args(["-hide_banner", "-nostdin", "-i"])
        .arg(path)
        .args(["-af", "ebur128=framelog=quiet", "-f", "null", "-"])
        .output()
        .unwrap();
    let printed = String::from_utf8(output.stderr).unwrap();
    let (_, after) = printed.rsplit_once("I:").unwrap();
    after.split_whitespace().next().unwrap().parse().unwrap()
}

#[test]
fn effects_change_length_and_volume() {
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("song.flac");
    sweep(&source, 6.0);
    let before = loudness(&source);

    let mut faster = job(Format::Flac, vec![entry(&source, &[])]);
    faster.effects.speed = 3.0;
    assert!((seconds(&output(&faster)) - 2.0).abs() < 0.1);

    let mut louder = job(Format::Flac, vec![entry(&source, &[])]);
    louder.effects.volume = 1.5;
    let made = converted(&louder);
    assert_eq!(made.warnings.len(), 1);
    assert!((loudness(&made.outputs[0]) - before - 3.5).abs() < 0.2);

    let mut standard = job(Format::Flac, vec![entry(&source, &[])]);
    standard.effects.standard_volume = true;
    standard.effects.volume = 0.1;
    let made = converted(&standard);
    assert!(made.warnings.is_empty());
    assert!((loudness(&made.outputs[0]) + 16.0).abs() < 0.2);

    let mut refused = job(Format::Flac, vec![entry(&source, &[])]);
    refused.effects.speed = 0.0;
    failure(&refused);
}

#[test]
fn encoded_sound_is_copied_as_it_is() {
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("song.mp3");
    sweep(&source, 6.0);
    let mut job = job(
        Format::Original,
        vec![entry(&source, &[cut(1.0, 2.0), cut(3.0, 5.0)])],
    );
    let path = output(&job);
    assert_eq!(path.file_name().unwrap(), "song-copy.mp3");
    assert_eq!(sound(&path)["bit_rate"], sound(&source)["bit_rate"]);
    assert_eq!(tag(&path, "title").as_deref(), Some("Sweep"));
    assert!((seconds(&path) - 3.0).abs() < 0.15);

    job.effects.volume = 2.0;
    assert!(failure(&job).contains("cannot apply effects"));
}

#[test]
fn a_failure_stops_only_its_entry() {
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("song.wav");
    sweep(&source, 1.0);
    let broken = folder.path().join("broken.wav");
    std::fs::write(&broken, "not a sound").unwrap();
    let missing = folder.path().join("missing.wav");
    let entries = vec![
        entry(&broken, &[]),
        entry(&source, &[]),
        entry(&missing, &[]),
        entry(&source, &[cut(0.5, 7.0)]),
    ];
    let mut job = job(Format::Flac, entries);
    job.originals = Originals::Delete;
    let outcomes = outcomes(&job);
    let succeeded: Vec<bool> = outcomes.iter().map(Result::is_ok).collect();
    assert_eq!(succeeded, [false, true, false, false]);
    assert!(
        outcomes[1]
            .as_ref()
            .unwrap()
            .original
            .as_ref()
            .unwrap()
            .is_kept
    );
    assert!(source.exists() && broken.exists());
    // The two sources and the one output: no staging is left.
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 3);
}

#[test]
fn only_a_source_converted_whole_is_removed() {
    let folder = tempfile::tempdir().unwrap();
    let source = |name: &str| {
        let path = folder.path().join(name);
        sweep(&path, 3.0);
        path
    };
    let whole = source("whole.flac");
    let cut_out = source("cut.flac");
    let damaged = source("damaged.flac");
    let bytes = std::fs::read(&damaged).unwrap();
    std::fs::write(&damaged, &bytes[..bytes.len() / 2]).unwrap();
    let film = folder.path().join("film.mkv");
    let picture = ["-f", "lavfi", "-i", "color=s=32x32:d=3:r=10"];
    ffmpeg(
        &[&picture[..], &["-i", whole.to_str().unwrap()]].concat(),
        &film,
    );
    let tracks = folder.path().join("tracks.mka");
    let twice = ["-i", whole.to_str().unwrap(), "-map", "0:a", "-map", "0:a"];
    ffmpeg(&twice, &tracks);

    let mut job = job(
        Format::Mp3,
        vec![
            entry(&whole, &[]),
            entry(&cut_out, &[cut(0.0, 1.0)]),
            entry(&damaged, &[]),
            entry(&film, &[]),
            entry(&tracks, &[]),
        ],
    );
    job.originals = Originals::Trash;
    let kept: Vec<Option<bool>> = outcomes(&job)
        .into_iter()
        .map(|outcome| Some(outcome.ok()?.original?.is_kept))
        .collect();
    assert_eq!(kept[0], Some(false));
    assert_eq!(kept[1], Some(true));
    assert_ne!(kept[2], Some(false));
    assert_eq!(kept[3..], [Some(true), Some(true)]);
    assert!(!whole.exists());
    assert!(
        [&cut_out, &damaged, &film, &tracks]
            .iter()
            .all(|path| path.exists())
    );

    // Both of its tracks take the file with them.
    let track = |stream| Entry {
        path: tracks.clone(),
        track: Some(Track {
            stream,
            of: 2,
            name: format!("track {stream}"),
        }),
        cuts: Vec::new(),
    };
    job.entries = vec![track(0), track(1)];
    assert!(outcomes(&job).iter().all(Result::is_ok));
    assert!(!tracks.exists());
}

#[test]
fn a_cancelled_job_leaves_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("long.flac");
    sweep(&source, 60.0);
    let mut job = job(Format::Opus, vec![entry(&source, &[]); 3]);
    job.effects.speed = 0.1;
    job.originals = Originals::Delete;
    let cancel = Cancel::default();
    let seen = Mutex::new(0.0);
    let outcomes = run(
        &job,
        &cancel,
        &|progress| {
            *seen.lock().unwrap() = progress.fraction;
            cancel.cancel();
        },
        &|_| panic!("a cancelled job removes nothing"),
    );
    assert!(
        outcomes
            .iter()
            .all(|outcome| *outcome == Err(Error::Cancelled))
    );
    assert!((0.0..1.0).contains(&*seen.lock().unwrap()));
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
}

#[test]
fn cancelling_keeps_the_source_of_what_was_done() {
    let folder = tempfile::tempdir().unwrap();
    let short = folder.path().join("short.wav");
    sweep(&short, 0.5);
    let long = folder.path().join("long.flac");
    sweep(&long, 60.0);
    let mut job = job(Format::Opus, vec![entry(&short, &[]), entry(&long, &[])]);
    job.effects.speed = 0.1;
    job.originals = Originals::Delete;
    let cancel = Cancel::default();
    let stop_after_short = |progress: Progress| {
        if progress.entry == 0 && progress.fraction == 1.0 {
            cancel.cancel();
        }
    };
    let outcomes = run(&job, &cancel, &stop_after_short, &|_| {
        panic!("a cancelled job removes nothing")
    });
    assert!(outcomes[0].is_ok());
    assert_eq!(outcomes[1], Err(Error::Cancelled));
}

#[test]
fn a_source_changed_meanwhile_makes_no_file() {
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("long.flac");
    sweep(&source, 60.0);
    let mut job = job(Format::Opus, vec![entry(&source, &[])]);
    job.effects.speed = 0.5;
    let change = |_| {
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&source)
            .unwrap();
        file.write_all(b"more").unwrap();
    };
    let outcomes = run(&job, &Cancel::default(), &change, &|_| Ok(()));
    let Err(Error::Failed { message, .. }) = &outcomes[0] else {
        panic!("{outcomes:?}");
    };
    assert!(message.starts_with("The source changed"), "{message}");
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
}

#[test]
fn any_file_name_is_only_a_name() {
    let folder = tempfile::tempdir().unwrap();
    let plain = folder.path().join("plain.wav");
    sweep(&plain, 0.5);
    for name in [
        &b"-i http:%03d 'x'.wav"[..],
        b"latin \xe9.wav",
        b"two\nlines|[0:a].wav",
    ] {
        let source = folder.path().join(OsStr::from_bytes(name));
        std::fs::copy(&plain, &source).unwrap();
        let cuts = [cut(0.0, 0.2), cut(0.3, 0.5)];
        for format in [Format::Flac, Format::Original] {
            let made = output(&job(format, vec![entry(&source, &cuts)]));
            assert!((seconds(&made) - 0.4).abs() < 0.1, "{made:?}");
        }
    }
}
