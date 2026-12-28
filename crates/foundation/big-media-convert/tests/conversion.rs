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

use big_audio_effects::noise_reduction::NoiseModel;
use big_media_convert::{
    AudioTrack, Cancel, Channels, Converted, Cut, CutUse, Cuts, Effects, Entry, Error, Format, Job,
    News, Noise, Originals, Outcome, Output, Track, audio_tracks, can_find_speech, find_speech,
    run,
};
use serde_json::Value;

mod tools;

use tools::{decoded, ffmpeg};

const RATE: usize = 48_000;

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
    let options = ["-map", "0:a:0", "-f", "s16le", "-c:a", "pcm_s16le"];
    let bytes = decoded(path, &options);
    let pairs = bytes.as_chunks::<2>().0;
    pairs.iter().map(|&pair| i16::from_le_bytes(pair)).collect()
}

fn probe(path: &Path) -> Value {
    tools::probe(path, &["-show_format", "-show_streams"])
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

/// A digest of each image attached to the sound.
fn images(path: &Path) -> Vec<Value> {
    let digests = ["-show_packets", "-show_data_hash", "SHA256"];
    let report = tools::probe(path, &[&["-select_streams", "v"][..], &digests].concat());
    let packets = report["packets"].as_array().unwrap();
    packets.iter().map(|one| one["data_hash"].clone()).collect()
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
        (Format::Ogg, "vorbis", true),
        (Format::Wav, "pcm_s16le", false),
        (Format::M4a, "aac", true),
        (Format::Opus, "opus", true),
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
        if takes_image {
            assert_eq!(images(path), images(&source), "{format:?}");
        }
        let tells = made.notes.iter().any(|note| note.starts_with("Artwork"));
        assert_eq!(tells, !takes_image, "{format:?}");
        if matches!(format, Format::Flac | Format::Wav | Format::Original) {
            assert!(samples(path) == samples(&source), "{format:?}");
        }
    }
}

/// FFmpeg decodes Speex without saying where its channels go.
#[test]
fn speex_becomes_any_format() {
    let folder = tempfile::tempdir().unwrap();
    let plain = folder.path().join("plain.flac");
    sweep(&plain, 1.0);
    let inputs = ["-i", plain.to_str().unwrap(), "-ar", "16000"];
    for channels in ["1", "2"] {
        let source = folder.path().join("voice.spx");
        ffmpeg(&[&inputs[..], &["-ac", channels]].concat(), &source);
        let parts = [cut(0.1, 0.3), cut(0.5, 0.9)];
        for format in [Format::Mp3, Format::Ogg, Format::M4a, Format::Opus] {
            for cuts in [&[][..], &parts] {
                let made = output(&job(format, vec![entry(&source, cuts)]));
                assert_eq!(sound(&made)["channels"].to_string(), channels, "{format:?}");
            }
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
    let little = [cut(1.0, 1.3), cut(8.0312, 8.50001)];
    for cuts in [&most[..], &little] {
        let made = output(&job(Format::Wav, vec![entry(&source, cuts)]));
        assert!(samples(&made) == parts(&whole, cuts), "{cuts:?}");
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
    sweep(&source, 3.0);
    let whole = samples(&source);
    let cuts: Vec<Cut> = (0..260)
        .rev()
        .map(|number| cut(f64::from(number) / 100.0, f64::from(number) / 100.0 + 0.005))
        .collect();
    let mut job = job(Format::Wav, vec![entry(&source, &cuts)]);
    job.cuts.in_marked_order = true;
    assert!(samples(&output(&job)) == parts(&whole, &cuts), "job");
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
fn joined_files_keep_the_finest_sound() {
    let folder = tempfile::tempdir().unwrap();
    let first = folder.path().join("first.flac");
    sweep(&first, 1.0);
    let second = folder.path().join("second.wav");
    let tone = "sine=frequency=300:sample_rate=96000:duration=2";
    ffmpeg(&["-f", "lavfi", "-i", tone, "-c:a", "pcm_s24le"], &second);
    for (format, rate) in [(Format::Flac, "96000"), (Format::Mp3, "48000")] {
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
        assert_eq!(sound(path)["sample_rate"], rate);
        if format == Format::Flac {
            assert_eq!(sound(path)["bits_per_raw_sample"], "24");
        }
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

/// The last number after `mark` in what `filter` prints of the sound at `path`.
fn measured(path: &Path, filter: &str, mark: &str) -> f64 {
    let output = Command::new("ffmpeg")
        .args(["-hide_banner", "-nostdin", "-i"])
        .arg(path)
        .args(["-af", filter, "-f", "null", "-"])
        .output()
        .unwrap();
    let printed = String::from_utf8(output.stderr).unwrap();
    let (_, after) = printed.rsplit_once(mark).unwrap();
    after.split_whitespace().next().unwrap().parse().unwrap()
}

fn loudness(path: &Path) -> f64 {
    measured(path, "ebur128=framelog=quiet", "I:")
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

/// Ogg has the time at the end of each page only.
#[test]
fn copied_ogg_parts_are_as_marked() {
    let folder = tempfile::tempdir().unwrap();
    let one = [cut(5.4, 8.0)];
    let two = [cut(2.3, 3.0), cut(14.6, 16.0)];
    for name in ["song.ogg", "song.opus"] {
        let source = folder.path().join(name);
        sweep(&source, 20.0);
        for cuts in [&one[..], &two] {
            let path = output(&job(Format::Original, vec![entry(&source, cuts)]));
            let wanted: f64 = cuts.iter().map(|cut| cut.stop - cut.start).sum();
            let played = samples(&path).len() as f64 / 2.0 / RATE as f64;
            for heard in [seconds(&path), played] {
                assert!((heard - wanted).abs() < 0.1, "{name} {cuts:?}: {heard}");
            }
        }
    }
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
    assert!(is_original_kept(&outcomes[1]));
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
        &|news| {
            if let News::Progress(progress) = news {
                *seen.lock().unwrap() = progress.fraction;
                cancel.cancel();
            }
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
    let stop_after_short = |news| {
        if matches!(news, News::Finished(0, _)) {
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

/// The parts of `whole` that `cuts` cover, one after another.
fn parts(whole: &[i16], cuts: &[Cut]) -> Vec<i16> {
    let parts = cuts.iter().flat_map(|&cut| part(whole, cut));
    parts.copied().collect()
}

fn is_original_kept(outcome: &Outcome) -> bool {
    outcome.as_ref().unwrap().original.as_ref().unwrap().is_kept
}

#[test]
fn cuts_of_lossy_sound_are_what_the_whole_has_there() {
    let folder = tempfile::tempdir().unwrap();
    for name in ["song.mp3", "song.ogg", "song.m4a"] {
        let source = folder.path().join(name);
        sweep(&source, 20.0);
        let whole = samples(&source);
        for cuts in [
            &[cut(12.0, 13.0)][..],
            &[cut(0.2, 0.7), cut(15.1, 16.000_01)],
        ] {
            let made = samples(&output(&job(Format::Wav, vec![entry(&source, cuts)])));
            assert!(made == parts(&whole, cuts), "{name} {cuts:?}");
        }
    }
}

#[test]
fn cuts_after_a_gap_follow_the_clock() {
    let folder = tempfile::tempdir().unwrap();
    let plain = folder.path().join("plain.wav");
    sweep(&plain, 10.0);
    // Two seconds are missing from the third on, and the clock goes on.
    let source = folder.path().join("gap.nut");
    let gap = "aselect=not(between(t\\,3\\,5))";
    let sound = ["-i", plain.to_str().unwrap(), "-af", gap];
    ffmpeg(&[&sound[..], &["-c:a", "pcm_s16le"]].concat(), &source);
    let whole = samples(&plain);
    for cuts in [
        &[cut(0.5, 2.5), cut(5.5, 9.0)][..],
        &[cut(0.5, 0.6), cut(8.0, 8.5)],
    ] {
        let made = samples(&output(&job(Format::Wav, vec![entry(&source, cuts)])));
        assert!(made == parts(&whole, cuts), "{cuts:?}");
    }

    // Too short to hear, and all that follows would be late by it.
    let short = folder.path().join("short.nut");
    let gap = "asetnsamples=1024,aselect=not(between(n\\,140\\,143))";
    let sound = ["-i", plain.to_str().unwrap(), "-af", gap];
    ffmpeg(&[&sound[..], &["-c:a", "pcm_s16le"]].concat(), &short);
    let cuts = [cut(1.0, 2.0), cut(4.0, 5.0)];
    let made = samples(&output(&job(Format::Wav, vec![entry(&short, &cuts)])));
    assert!(made == parts(&whole, &cuts), "short");
}

/// A recording of a radio does this between programs.
#[test]
fn a_sound_that_changes_its_format_is_cut_and_measured_whole() {
    let folder = tempfile::tempdir().unwrap();
    let make = |name: &str, tone: &str, more: &[&str]| {
        let path = folder.path().join(name);
        ffmpeg(&[&["-f", "lavfi", "-i", tone][..], more].concat(), &path);
        std::fs::read(path).unwrap()
    };
    let loud = make("1.aac", "sine=300:r=48000:d=6,volume=4", &["-ac", "2"]);
    let quiet = make("2.aac", "sine=900:r=48000:d=6,volume=0.2", &["-ac", "1"]);
    let source = folder.path().join("radio.aac");
    std::fs::write(&source, [loud, quiet].concat()).unwrap();

    let cuts = [cut(1.0, 5.0), cut(7.0, 11.0)];
    let made = output(&job(Format::Wav, vec![entry(&source, &cuts)]));
    assert!((seconds(&made) - 8.0).abs() < 0.001, "{}", seconds(&made));
    let mut standard = job(Format::Flac, vec![entry(&source, &[])]);
    standard.effects.standard_volume = true;
    let made = output(&standard);
    assert!(peak(&made) <= -1.2, "{}", peak(&made));
    assert!((seconds(&made) - 12.0).abs() < 0.1, "{}", seconds(&made));
}

/// The program is another package, which not every computer has.
#[test]
fn noise_without_a_voice_is_one_pause() {
    if !can_find_speech() {
        return;
    }
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("noise.flac");
    let noise = "anoisesrc=color=pink:amplitude=0.05:duration=4.005:sample_rate=44100";
    ffmpeg(&["-f", "lavfi", "-i", noise, "-ac", "2"], &source);
    let mut heard = 0.0;
    let speech = find_speech(&source, "a:0", 3, &Cancel::default(), |seconds| {
        assert!(seconds >= heard);
        heard = seconds;
    });
    let speech = speech.unwrap();
    assert!((speech.seconds() - 4.005).abs() < 0.001);
    assert_eq!(speech.seconds(), heard);
    assert_eq!(speech.pauses(1.0), [cut(0.0, speech.seconds())]);

    let absent = folder.path().join("absent.wav");
    let refused = find_speech(&absent, "a:0", 3, &Cancel::default(), |_| {});
    assert!(refused.is_err());
}

/// The program is another package, which not every computer has.
#[test]
fn the_offline_denoiser_takes_a_sound_that_changes_its_format() {
    if Command::new("dpdfnet-enhance")
        .arg("--help")
        .output()
        .is_err()
    {
        return;
    }
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("radio.aac");
    let halves = ["2", "1"].map(|channels| {
        let half = folder.path().join("half.aac");
        let tone = ["-f", "lavfi", "-i", "sine=300:r=48000:d=6"];
        ffmpeg(&[&tone[..], &["-ac", channels]].concat(), &half);
        std::fs::read(half).unwrap()
    });
    std::fs::write(&source, halves.concat()).unwrap();
    let cuts = [cut(1.0, 5.0), cut(7.0, 11.0)];
    let mut job = job(Format::Wav, vec![entry(&source, &cuts)]);
    job.effects.noise = Some(Noise {
        model: NoiseModel::DpdfNet2,
        strength: 0.5,
        voice_only: None,
    });
    let made = output(&job);
    assert!((seconds(&made) - 8.0).abs() < 0.05, "{}", seconds(&made));
}

/// The silence before the sound is there, as without the change.
#[test]
fn a_late_sound_that_changes_its_format_follows_the_clock() {
    let folder = tempfile::tempdir().unwrap();
    let make = |name: &str, channels: &str| {
        let path = folder.path().join(name);
        let tone = ["-f", "lavfi", "-i", "sine=300:r=48000:d=6"];
        ffmpeg(&[&tone[..], &["-ac", channels]].concat(), &path);
        std::fs::read(path).unwrap()
    };
    let whole = folder.path().join("both.ac3");
    std::fs::write(&whole, [make("1.ac3", "2"), make("2.ac3", "1")].concat()).unwrap();
    let film = folder.path().join("film.mkv");
    let picture = ["-f", "lavfi", "-i", "color=s=32x32:d=15:r=10"];
    let late = ["-itsoffset", "2", "-i", whole.to_str().unwrap()];
    ffmpeg(&[&picture[..], &late, &["-c:a", "copy"]].concat(), &film);
    let cuts = [cut(0.0, 5.0), cut(9.0, 13.0)];
    let made = output(&job(Format::Wav, vec![entry(&film, &cuts)]));
    assert!((seconds(&made) - 9.0).abs() < 0.001, "{}", seconds(&made));
    let first = samples(&made).iter().position(|sample| sample.abs() > 100);
    let start = first.unwrap() as f64 / (2 * RATE) as f64;
    assert!((start - 2.0).abs() < 0.02, "{start}");
}

/// True peak in dB.
fn peak(path: &Path) -> f64 {
    measured(path, "ebur128=peak=true:framelog=quiet", "Peak:")
}

#[test]
fn standard_volume_measures_the_channels_it_writes() {
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("film.flac");
    // The same short clicks in every channel add up when mixed.
    let click = "0.5*sin(2*PI*500*t)*lt(mod(t\\,1)\\,0.02)";
    let six = format!("aevalsrc={}:c=5.1:d=6", [click; 6].join("|"));
    ffmpeg(&["-f", "lavfi", "-i", &six], &source);
    let mut job = job(Format::Opus, vec![entry(&source, &[])]);
    job.output.channels = Some(Channels::Stereo);
    job.effects.standard_volume = true;
    // An encoder of whole numbers would have the sum scaled down.
    let made = output(&job);
    assert!(peak(&made) <= -0.5, "{}", peak(&made));
}

#[test]
fn thousands_of_cuts_lose_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("talk.wav");
    sweep(&source, 60.0);
    let cuts: Vec<Cut> = (0..5000)
        .map(|number| f64::from(number) * 0.012)
        .map(|start| cut(start, start + 0.01))
        .collect();
    let made = output(&job(Format::Wav, vec![entry(&source, &cuts)]));
    assert!(samples(&made) == parts(&samples(&source), &cuts), "talk");
}

#[test]
fn tags_of_ogg_reach_every_format() {
    let folder = tempfile::tempdir().unwrap();
    for name in ["song.ogg", "talk.opus"] {
        let source = folder.path().join(name);
        sweep(&source, 1.0);
        for format in [Format::Mp3, Format::M4a, Format::Flac, Format::Opus] {
            let made = output(&job(format, vec![entry(&source, &[])]));
            assert_eq!(tag(&made, "title").as_deref(), Some("Sweep"), "{made:?}");
        }
    }
}

#[test]
fn tags_kept_beside_the_sound_reach_the_output() {
    let folder = tempfile::tempdir().unwrap();
    let ogg = folder.path().join("song.ogg");
    sweep(&ogg, 1.0);
    let source = folder.path().join("song.mka");
    ffmpeg(&["-i", ogg.to_str().unwrap(), "-c", "copy"], &source);
    for format in [Format::Mp3, Format::Flac] {
        let made = output(&job(format, vec![entry(&source, &[])]));
        assert_eq!(tag(&made, "artist").as_deref(), Some("Nobody"), "{made:?}");
    }
}

#[test]
fn tags_a_format_cannot_hold_are_named() {
    let folder = tempfile::tempdir().unwrap();
    let plain = folder.path().join("plain.flac");
    sweep(&plain, 1.0);
    let source = folder.path().join("song.flac");
    let more = [
        "-metadata",
        "album_artist=Somebody",
        "-metadata",
        "lyrics=La",
    ];
    ffmpeg(
        &[&["-i", plain.to_str().unwrap()][..], &more].concat(),
        &source,
    );
    let notes = |format| converted(&job(format, vec![entry(&source, &[])])).notes;
    let told = "These tags are not in the converted file: album_artist, lyrics.";
    assert_eq!(notes(Format::Wav), [told]);
    for format in [Format::Mp3, Format::M4a, Format::Ogg, Format::Original] {
        let is_named = |note: &String| note.starts_with("These tags");
        assert!(!notes(format).iter().any(is_named), "{format:?}");
    }
}

#[test]
fn level_tags_go_when_the_level_changes() {
    let folder = tempfile::tempdir().unwrap();
    let plain = folder.path().join("plain.flac");
    sweep(&plain, 1.0);
    let source = folder.path().join("song.flac");
    let gain = ["-metadata", "REPLAYGAIN_TRACK_GAIN=-9 dB", "-c", "copy"];
    ffmpeg(
        &[&["-i", plain.to_str().unwrap()][..], &gain].concat(),
        &source,
    );
    let mut job = job(Format::Ogg, vec![entry(&source, &[])]);
    assert!(tag(&output(&job), "REPLAYGAIN_TRACK_GAIN").is_some());
    job.effects.volume = 0.5;
    assert_eq!(tag(&output(&job), "REPLAYGAIN_TRACK_GAIN"), None);
}

#[test]
fn every_image_is_kept_with_its_name() {
    let folder = tempfile::tempdir().unwrap();
    let plain = folder.path().join("plain.flac");
    sweep(&plain, 1.0);
    let source = folder.path().join("song.flac");
    let red = ["-f", "lavfi", "-i", "color=red:s=32x32:d=1:r=1"];
    let blue = ["-f", "lavfi", "-i", "color=blue:s=16x16:d=1:r=1"];
    let maps = ["-map", "0", "-map", "1", "-map", "2", "-c:v", "png"];
    let marks = [
        "-disposition:v",
        "attached_pic",
        "-metadata:s:v:1",
        "title=Back",
    ];
    let inputs = ["-i", plain.to_str().unwrap()];
    ffmpeg(&[&inputs[..], &red, &blue, &maps, &marks].concat(), &source);
    for format in [Format::Mp3, Format::Flac, Format::M4a] {
        let made = converted(&job(format, vec![entry(&source, &[])]));
        let report = probe(&made.outputs[0]);
        let streams = report["streams"].as_array().unwrap();
        let widths: Vec<_> = streams
            .iter()
            .filter(|stream| stream["codec_type"] == "video")
            .map(|image| image["width"].as_u64().unwrap())
            .collect();
        assert_eq!(widths, [32, 16], "{format:?}");
        assert_eq!(made.notes, [""; 0], "{format:?}");
        if format != Format::M4a {
            assert_eq!(streams[2]["tags"]["title"], "Back", "{format:?}");
        }
    }
}

#[test]
fn a_source_with_lost_chapters_is_kept() {
    let folder = tempfile::tempdir().unwrap();
    let plain = folder.path().join("plain.flac");
    sweep(&plain, 4.0);
    let list = folder.path().join("chapters.txt");
    let chapter = |start, end| format!("[CHAPTER]\nTIMEBASE=1/1\nSTART={start}\nEND={end}\n");
    let text = format!(";FFMETADATA1\n{}{}", chapter(0, 2), chapter(2, 4));
    std::fs::write(&list, text).unwrap();
    let book = |name: &str| {
        let path = folder.path().join(name);
        let inputs = ["-i", plain.to_str().unwrap(), "-i", list.to_str().unwrap()];
        ffmpeg(&[&inputs[..], &["-map_chapters", "1"]].concat(), &path);
        path
    };
    let chapters = |path: &Path| {
        let report = tools::probe(path, &["-show_chapters"]);
        report["chapters"].as_array().unwrap().len()
    };
    for (number, (format, speed, is_kept)) in [
        (Format::Mp3, 1.0, false),
        (Format::M4a, 1.0, false),
        (Format::Opus, 1.0, false),
        (Format::Mp3, 2.0, true),
        (Format::Flac, 1.0, true),
        (Format::Ogg, 1.0, true),
        (Format::Wav, 1.0, true),
    ]
    .into_iter()
    .enumerate()
    {
        let source = book(&format!("book-{number}.mka"));
        let mut job = job(format, vec![entry(&source, &[])]);
        job.effects.speed = speed;
        job.originals = Originals::Delete;
        let outcome = outcomes(&job).remove(0);
        assert_eq!(is_original_kept(&outcome), is_kept, "{format:?} {speed}");
        let made = outcome.unwrap();
        let expected = if is_kept { 0 } else { 2 };
        assert_eq!(chapters(&made.outputs[0]), expected, "{format:?} {speed}");
        let tells = made.notes.iter().any(|note| note.contains("chapters"));
        assert_eq!(tells, is_kept, "{format:?} {speed}");
    }
}

#[test]
fn a_source_with_lost_tags_or_artwork_is_kept() {
    let folder = tempfile::tempdir().unwrap();
    let plain = folder.path().join("plain.flac");
    sweep(&plain, 1.0);
    let inputs = ["-i", plain.to_str().unwrap()];
    let red = ["-f", "lavfi", "-i", "color=red:s=32x32:d=1:r=1"];
    let marks = ["-c:v", "png", "-disposition:v", "attached_pic"];
    let artwork = [&red[..], &marks].concat();
    let tags = ["-metadata", "lyrics=La"];
    for (number, (more, format, is_kept)) in [
        (&artwork[..], Format::Mp3, false),
        (&artwork, Format::Opus, false),
        (&artwork, Format::Wav, true),
        (&tags, Format::Mp3, false),
        (&tags, Format::Wav, true),
    ]
    .into_iter()
    .enumerate()
    {
        let source = folder.path().join(format!("song-{number}.flac"));
        ffmpeg(&[&inputs[..], more].concat(), &source);
        let mut job = job(format, vec![entry(&source, &[])]);
        job.originals = Originals::Delete;
        let outcome = outcomes(&job).remove(0);
        assert_eq!(is_original_kept(&outcome), is_kept, "{format:?} {more:?}");
        assert_eq!(source.exists(), is_kept);
    }
}

/// The first of them gives the new file its tags and artwork.
#[test]
fn a_joined_source_that_says_more_is_kept() {
    let folder = tempfile::tempdir().unwrap();
    let plain = folder.path().join("plain.flac");
    sweep(&plain, 1.0);
    let part = |name: &str, color: &str, tags: [&str; 2]| {
        let path = folder.path().join(format!("{name}.mp3"));
        let image = format!("color={color}:s=32x32:d=1:r=1");
        let inputs = ["-i", plain.to_str().unwrap(), "-f", "lavfi", "-i", &image];
        let marks = "-map 0 -map 1 -c:v png -disposition:v attached_pic";
        let marks: Vec<_> = marks.split(' ').collect();
        let tags = tags.map(|tag| ["-metadata", tag]).concat();
        ffmpeg(&[&inputs[..], &marks, &tags].concat(), &path);
        path
    };
    for (color, artist, is_kept) in [
        ("red", "artist=Ana", false),
        ("blue", "artist=Ana", true),
        ("red", "artist=Bia", true),
    ] {
        let first = part("first", "red", ["title=One", "artist=Ana"]);
        let second = part("second", color, ["title=Two", artist]);
        let entries = vec![entry(&first, &[]), entry(&second, &[])];
        let mut job = job(Format::Mp3, entries);
        job.join = true;
        job.originals = Originals::Delete;
        let outcomes = outcomes(&job);
        assert!(!is_original_kept(&outcomes[0]), "{color} {artist}");
        assert_eq!(is_original_kept(&outcomes[1]), is_kept, "{color} {artist}");
        assert_eq!(second.exists(), is_kept);
    }
}

/// The length is right: only what FFmpeg says tells that sound is missing.
#[test]
fn a_source_with_damaged_sound_is_kept() {
    let folder = tempfile::tempdir().unwrap();
    for (name, format) in [
        ("damaged.wv", Format::Flac),
        ("damaged.wv", Format::Opus),
        ("damaged.tta", Format::Flac),
    ] {
        for channels in ["1", "2"] {
            let plain = folder.path().join("plain.wav");
            sweep(&plain, 5.0);
            let source = folder.path().join(name);
            ffmpeg(&["-i", plain.to_str().unwrap(), "-ac", channels], &source);
            let mut bytes = std::fs::read(&source).unwrap();
            let middle = bytes.len() / 2;
            bytes[middle..middle + 200].fill(0x55);
            std::fs::write(&source, bytes).unwrap();
            let mut job = job(format, vec![entry(&source, &[])]);
            job.originals = Originals::Delete;
            assert!(is_original_kept(&outcomes(&job)[0]), "{name} {channels}");
            assert!(source.exists());
        }
    }
}

#[test]
fn precision_follows_what_a_codec_decodes_to() {
    let folder = tempfile::tempdir().unwrap();
    let plain = folder.path().join("plain.wav");
    sweep(&plain, 1.0);
    let inputs = ["-i", plain.to_str().unwrap()];
    for codec in ["pcm_mulaw", "adpcm_ima_wav"] {
        let voice = folder.path().join("voice.wav");
        ffmpeg(&[&inputs[..], &["-c:a", codec]].concat(), &voice);
        for (format, expected) in [(Format::Wav, "pcm_s16le"), (Format::Flac, "flac")] {
            let made = output(&job(format, vec![entry(&voice, &[])]));
            assert_eq!(sound(&made)["codec_name"], expected);
            assert!(samples(&made) == samples(&voice), "{codec} {format:?}");
        }
    }
    let float = folder.path().join("float.wv");
    let precise = ["-c:a", "wavpack", "-sample_fmt", "fltp"];
    ffmpeg(&[&inputs[..], &precise].concat(), &float);
    let mut job = job(Format::Flac, vec![entry(&float, &[])]);
    assert!(failure(&job).starts_with("FLAC cannot preserve"));
    job.output.allow_precision_loss = true;
    output(&job);
}

#[test]
fn copied_flac_parts_are_exact() {
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("song.flac");
    sweep(&source, 10.0);
    for cuts in [&[cut(2.345, 6.0)][..], &[cut(1.0, 2.0), cut(3.3, 4.4)]] {
        let made = output(&job(Format::Original, vec![entry(&source, cuts)]));
        assert!(samples(&made) == parts(&samples(&source), cuts), "{cuts:?}");
        let expected: f64 = cuts.iter().map(|cut| cut.stop - cut.start).sum();
        assert!((seconds(&made) - expected).abs() < 0.001);
    }
}

/// The cut begins 8 samples before a block of the source ends, fewer than a
/// FLAC block may have.
#[test]
fn flac_part_may_begin_at_the_end_of_a_block() {
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("song.flac");
    sweep(&source, 10.0);
    let start = f64::from(100 * 4096 - 8) / 48_000.0;
    for cuts in [&[cut(start, 9.5)][..], &[cut(1.0, 2.0), cut(start, 9.5)]] {
        let made = output(&job(Format::Flac, vec![entry(&source, cuts)]));
        assert!(samples(&made) == parts(&samples(&source), cuts), "{cuts:?}");
    }
}

#[test]
fn high_rate_becomes_the_nearest_vorbis_has() {
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("master.flac");
    ffmpeg(&["-f", "lavfi", "-i", "sine=r=96000:d=1"], &source);
    let made = output(&job(Format::Ogg, vec![entry(&source, &[])]));
    assert_eq!(sound(&made)["sample_rate"], "48000");
}

#[test]
fn opus_and_vorbis_take_what_is_near() {
    let folder = tempfile::tempdir().unwrap();
    let film = folder.path().join("film.flac");
    let side = "anoisesrc=d=1:a=0.1,aformat=channel_layouts=5.1(side)";
    ffmpeg(&["-f", "lavfi", "-i", side], &film);
    let made = output(&job(Format::Opus, vec![entry(&film, &[])]));
    assert_eq!(sound(&made)["channels"], 6);
    let voice = folder.path().join("voice.wav");
    ffmpeg(&["-f", "lavfi", "-i", "sine=r=8000:d=1"], &voice);
    for format in [Format::Opus, Format::Ogg] {
        let mut job = job(format, vec![entry(&voice, &[])]);
        job.output.bitrate = Some(320);
        output(&job);
    }
}

#[test]
fn the_queue_decides_who_gets_a_name() {
    let folder = tempfile::tempdir().unwrap();
    let long = folder.path().join("song.flac");
    sweep(&long, 30.0);
    let short = folder.path().join("song.wav");
    sweep(&short, 1.0);
    let entries = vec![entry(&long, &[]), entry(&short, &[])];
    let job = job(Format::Opus, entries);
    let advanced = Mutex::new(Vec::new());
    let note = |news| {
        if let News::Progress(progress) = news {
            advanced.lock().unwrap().push(progress.entry);
        }
    };
    let outcomes = run(&job, &Cancel::default(), &note, &|_| Ok(()));
    // The second is not held back until the first is done.
    let advanced = advanced.into_inner().unwrap();
    let second = advanced.iter().position(|&entry| entry == 1);
    assert!(second < advanced.iter().rposition(|&entry| entry == 0));
    let names = outcomes.iter().map(|outcome| {
        let path = &outcome.as_ref().unwrap().outputs[0];
        path.file_name().unwrap().to_str().unwrap()
    });
    assert_eq!(names.collect::<Vec<_>>(), ["song.opus", "song-1.opus"]);
}

#[test]
fn a_folder_can_look_like_a_url() {
    let folder = tempfile::tempdir().unwrap();
    let inside = folder.path().join("what? #1 100%25");
    std::fs::create_dir(&inside).unwrap();
    let source = inside.join("song.mp3");
    sweep(&source, 5.0);
    let cuts = [cut(1.0, 2.0), cut(3.0, 4.0)];
    let made = output(&job(Format::Original, vec![entry(&source, &cuts)]));
    assert!((seconds(&made) - 2.0).abs() < 0.15);
}

#[test]
fn a_pipe_and_a_folder_are_refused_without_reading_them() {
    let folder = tempfile::tempdir().unwrap();
    let pipe = folder.path().join("pipe.wav");
    let status = Command::new("mkfifo").arg(&pipe).status().unwrap();
    assert!(status.success());
    let message = failure(&job(Format::Mp3, vec![entry(&pipe, &[])]));
    assert_eq!(message, "Select a valid local media file.");
    let message = failure(&job(Format::Mp3, vec![entry(folder.path(), &[])]));
    assert!(message.starts_with("Folders cannot be added."));
}

#[test]
fn a_video_lists_its_audio_tracks() {
    let folder = tempfile::tempdir().unwrap();
    let video = folder.path().join("film.mkv");
    let sound = "sine=r=44100:d=2";
    let picture = "color=s=16x16:d=2";
    ffmpeg(
        &[
            &["-f", "lavfi", "-i", picture, "-f", "lavfi", "-i", sound][..],
            &[
                "-map", "0:v", "-map", "1:a", "-map", "1:a", "-c:a:0", "flac",
            ],
            &[
                "-c:a:1",
                "ac3",
                "-ac:a:1",
                "2",
                "-metadata:s:a:1",
                "language=por",
            ],
        ]
        .concat(),
        &video,
    );
    let tracks = audio_tracks(&video, &Cancel::default()).unwrap();
    let facts: Vec<_> = tracks
        .iter()
        .map(|track| {
            let AudioTrack {
                stream, channels, ..
            } = *track;
            (
                stream,
                track.codec.as_str(),
                channels,
                track.language.as_str(),
            )
        })
        .collect();
    assert_eq!(facts, [(1, "flac", 1, ""), (2, "ac3", 2, "por")]);
    assert!(tracks.iter().all(|track| track.sample_rate == 44_100));
    assert!(
        tracks
            .iter()
            .all(|track| (track.seconds.unwrap() - 2.0).abs() < 0.1)
    );

    let silent = folder.path().join("silent.mkv");
    ffmpeg(&["-f", "lavfi", "-i", picture], &silent);
    assert!(audio_tracks(&silent, &Cancel::default()).is_err());
}
